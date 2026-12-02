use crate::{
    audio,
    config::ConfigStore,
    dsp::{Analyzer, AudioSnapshot, apply_input_gain, downmix_interleaved},
    model::{AppConfig, Effect, Preset},
    render::{ControllerFrame, Renderer},
    wled,
};
use anyhow::{Result, bail};
use parking_lot::RwLock;
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

const VIOLIN_AUDIO_TIMEOUT: Duration = Duration::from_millis(160);

#[derive(Debug, Clone, Serialize)]
pub struct LiveMessage {
    pub running: bool,
    pub level: f32,
    pub onset_strength: f32,
    pub bass_confidence: f32,
    pub drum_confidence: f32,
    pub bass_strength: f32,
    pub drum_strength: f32,
    pub bass_event_id: u64,
    pub drum_event_id: u64,
    pub beat_bpm: f32,
    pub beat_confidence: f32,
    pub beat_strength: f32,
    pub beat_event_id: u64,
    pub beat_tick: u8,
    pub beat_auto_division: u8,
    pub spectrum: Vec<f32>,
    pub chroma: [f32; 12],
    pub notes: Vec<u8>,
    pub colorchord_chroma: [f32; 12],
    pub colorchord_notes: Vec<u8>,
    pub violin_note: Option<u8>,
    pub event_id: u64,
    pub frames: Vec<ControllerFrame>,
    pub error: Option<String>,
}

impl Default for LiveMessage {
    fn default() -> Self {
        Self {
            running: false,
            level: 0.0,
            onset_strength: 0.0,
            bass_confidence: 0.0,
            drum_confidence: 0.0,
            bass_strength: 0.0,
            drum_strength: 0.0,
            bass_event_id: 0,
            drum_event_id: 0,
            beat_bpm: 0.0,
            beat_confidence: 0.0,
            beat_strength: 0.0,
            beat_event_id: 0,
            beat_tick: 0,
            beat_auto_division: 1,
            spectrum: vec![],
            chroma: [0.0; 12],
            notes: vec![],
            colorchord_chroma: [0.0; 12],
            colorchord_notes: vec![],
            violin_note: None,
            event_id: 0,
            frames: vec![],
            error: None,
        }
    }
}

pub struct AppState {
    pub config: Arc<RwLock<AppConfig>>,
    pub store: ConfigStore,
    pub runtime: Runtime,
}

impl AppState {
    pub fn new(config: AppConfig, store: ConfigStore) -> Arc<Self> {
        let config = Arc::new(RwLock::new(config));
        Arc::new_cyclic(|weak| Self {
            config: config.clone(),
            store,
            runtime: Runtime::new(config, weak.clone()),
        })
    }
    pub fn save(&self) -> Result<()> {
        self.store.save(&self.config.read())
    }
}

pub struct Runtime {
    config: Arc<RwLock<AppConfig>>,
    app: std::sync::Weak<AppState>,
    running: Arc<AtomicBool>,
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    live: broadcast::Sender<LiveMessage>,
}

impl Runtime {
    fn new(config: Arc<RwLock<AppConfig>>, app: std::sync::Weak<AppState>) -> Self {
        let (live, _) = broadcast::channel(32);
        Self {
            config,
            app,
            running: Arc::new(AtomicBool::new(false)),
            task: tokio::sync::Mutex::new(None),
            live,
        }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<LiveMessage> {
        self.live.subscribe()
    }
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
    pub async fn start(&self) -> Result<()> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let config_snapshot = self.config.read().clone();
        config_snapshot.validate()?;
        if config_snapshot.active_layout_id.is_none() || config_snapshot.active_preset_id.is_none()
        {
            self.running.store(false, Ordering::SeqCst);
            bail!("Kein aktives Layout oder Preset ausgewählt");
        }
        let (audio_tx, mut audio_rx) = mpsc::channel(16);
        let capture = match audio::start(config_snapshot.audio.clone(), audio_tx).await {
            Ok(c) => c,
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                return Err(e);
            }
        };
        let config = self.config.clone();
        let live = self.live.clone();
        let running = self.running.clone();
        let _app = self.app.clone();
        let task = tokio::spawn(async move {
            let (network_tx, mut network_rx) = tokio::sync::watch::channel::<
                Option<(Vec<crate::model::Controller>, Vec<ControllerFrame>)>,
            >(None);
            let network_task = tokio::spawn(async move {
                while network_rx.changed().await.is_ok() {
                    let next = network_rx.borrow_and_update().clone();
                    if let Some((controllers, frames)) = next {
                        wled::send_frames(&controllers, frames).await;
                    }
                }
            });
            let mut analyzer: Option<Analyzer> = None;
            let mut analyzer_sample_rate: Option<u32> = None;
            let mut snapshot = AudioSnapshot::default();
            let mut renderer = Renderer::default();
            let mut last_frame = Instant::now();
            let mut last_audio_packet = last_frame;
            let mut current_fps = 30u64;
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_millis(1000 / current_fps));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            while running.load(Ordering::Relaxed) {
                let fps = config
                    .read()
                    .active_preset_id
                    .and_then(|id| {
                        config
                            .read()
                            .presets
                            .iter()
                            .find(|p| p.id == id)
                            .map(|p| p.fps)
                    })
                    .unwrap_or(30) as u64;
                if fps != current_fps {
                    current_fps = fps;
                    ticker = tokio::time::interval(std::time::Duration::from_millis(1000 / fps));
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                }
                tokio::select! {
                    Some(chunk) = audio_rx.recv() => {
                        let now = Instant::now();
                        let audio_gap = now.duration_since(last_audio_packet) >= VIOLIN_AUDIO_TIMEOUT;
                        last_audio_packet = now;
                        if analyzer_sample_rate != Some(chunk.sample_rate) {
                            analyzer = Some(Analyzer::new(chunk.sample_rate));
                            analyzer_sample_rate = Some(chunk.sample_rate);
                            snapshot.violin_note = None;
                        }
                        let mut mono = downmix_interleaved(&chunk.samples, chunk.channels);
                        let (gain, threshold, violin) = {
                            let cfg = config.read();
                            let preset = cfg.active_preset_id.and_then(|id| {
                                cfg.presets.iter().find(|preset| preset.id == id)
                            });
                            let violin = preset.is_some_and(|preset| {
                                preset.effects.iter().any(|assignment| matches!(
                                    assignment.effect,
                                    Effect::ViolinSegments { .. } | Effect::ViolinMotion { .. }
                                ))
                            });
                            (cfg.audio.input_gain, onset_threshold(preset), violin)
                        };
                        apply_input_gain(&mut mono, gain);
                        if let Some(analyzer) = &mut analyzer {
                            if audio_gap {
                                analyzer.set_violin_tracking(false);
                            }
                            analyzer.set_violin_tracking(violin);
                            if let Some(next) = analyzer.push(&mono, threshold) {
                                snapshot = next;
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        let now = Instant::now(); let dt = now.duration_since(last_frame).as_secs_f32(); last_frame = now;
                        if now.duration_since(last_audio_packet) >= VIOLIN_AUDIO_TIMEOUT {
                            snapshot.violin_note = None;
                        }
                        let cfg = config.read().clone();
                        let frames = renderer.render(&cfg, &snapshot, dt);
                        let preview = LiveMessage {
                            running: true,
                            level: snapshot.level,
                            onset_strength: snapshot.onset_strength,
                            bass_confidence: snapshot.bass_confidence,
                            drum_confidence: snapshot.drum_confidence,
                            bass_strength: snapshot.bass_strength,
                            drum_strength: snapshot.drum_strength,
                            bass_event_id: snapshot.bass_event_id,
                            drum_event_id: snapshot.drum_event_id,
                            beat_bpm: snapshot.beat_bpm,
                            beat_confidence: snapshot.beat_confidence,
                            beat_strength: snapshot.beat_strength,
                            beat_event_id: snapshot.beat_event_id,
                            beat_tick: snapshot.beat_tick,
                            beat_auto_division: snapshot.beat_auto_division,
                            spectrum: downsample(&snapshot.spectrum, 64),
                            chroma: snapshot.chroma,
                            notes: snapshot.notes.clone(),
                            colorchord_chroma: snapshot.colorchord_chroma,
                            colorchord_notes: snapshot.colorchord_notes.clone(),
                            violin_note: snapshot.violin_note,
                            event_id: snapshot.event_id,
                            frames: frames.clone(),
                            error: None,
                        };
                        let _ = live.send(preview);
                        network_tx.send_replace(Some((cfg.controllers.clone(), frames)));
                    }
                }
            }
            capture.stop().await;
            drop(network_tx);
            network_task.abort();
            let _ = network_task.await;
            let _ = live.send(LiveMessage::default());
        });
        *self.task.lock().await = Some(task);
        Ok(())
    }
    pub async fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(task) = self.task.lock().await.take() {
            let _ = task.await;
        }
    }
}

fn onset_threshold(preset: Option<&Preset>) -> f32 {
    preset
        .and_then(|p| {
            p.effects
                .iter()
                .filter_map(|e| match e.effect {
                    Effect::NoteFlow {
                        onset_threshold, ..
                    } => Some(onset_threshold),
                    _ => None,
                })
                .reduce(f32::min)
        })
        .unwrap_or(0.25)
}
fn downsample(values: &[f32], count: usize) -> Vec<f32> {
    if values.is_empty() {
        return vec![0.0; count];
    }
    (0..count)
        .map(|i| {
            let start = i * values.len() / count;
            let end = ((i + 1) * values.len() / count)
                .max(start + 1)
                .min(values.len());
            values[start..end].iter().copied().fold(0.0, f32::max)
        })
        .collect()
}
