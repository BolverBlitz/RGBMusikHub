use crate::model::AudioSettings;
use anyhow::Result;
use serde::Serialize;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

#[derive(Debug)]
pub struct AudioChunk {
    pub samples: Vec<f32>,
    pub channels: usize,
    pub sample_rate: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub struct CaptureHandle {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}
impl CaptureHandle {
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

pub async fn endpoints() -> Result<Vec<AudioEndpoint>> {
    platform::endpoints().await
}

pub async fn start(
    settings: AudioSettings,
    sender: mpsc::Sender<AudioChunk>,
) -> Result<CaptureHandle> {
    let (stop, receiver) = watch::channel(false);
    let task = platform::spawn(settings, sender, receiver).await?;
    Ok(CaptureHandle { stop, task })
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub async fn endpoints() -> Result<Vec<AudioEndpoint>> {
        Ok(vec![])
    }
    pub async fn spawn(
        _: AudioSettings,
        _: mpsc::Sender<AudioChunk>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<JoinHandle<()>> {
        Ok(tokio::spawn(async move {
            let _ = stop.changed().await;
        }))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    // The concrete WASAPI implementation lives behind this module so the DSP,
    // web server and test suite remain portable. It is filled by a blocking COM
    // capture thread and never runs on Tokio worker threads.
    pub async fn endpoints() -> Result<Vec<AudioEndpoint>> {
        tokio::task::spawn_blocking(list_endpoints).await?
    }
    pub async fn spawn(
        settings: AudioSettings,
        sender: mpsc::Sender<AudioChunk>,
        stop: watch::Receiver<bool>,
    ) -> Result<JoinHandle<()>> {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn_blocking(move || {
            let mut started = Some(started_tx);
            while !*stop.borrow() {
                if let Err(error) =
                    capture_loop(settings.clone(), sender.clone(), stop.clone(), &mut started)
                {
                    if let Some(started) = started.take() {
                        let _ = started.send(Err(format!("{error:#}")));
                        return;
                    }
                    tracing::warn!(error = %format!("{error:#}"), "WASAPI-Aufnahme wird neu verbunden");
                }
                if !*stop.borrow() {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        });
        match started_rx.await {
            Ok(Ok(())) => Ok(task),
            Ok(Err(message)) => {
                let _ = task.await;
                anyhow::bail!("Audioaufnahme konnte nicht gestartet werden: {message}")
            }
            Err(_) => {
                let result = task.await;
                anyhow::bail!("Audio-Aufnahmethread wurde unerwartet beendet: {result:?}")
            }
        }
    }

    fn list_endpoints() -> Result<Vec<AudioEndpoint>> {
        use wasapi::{DeviceEnumerator, Direction, initialize_mta};
        initialize_mta()
            .ok()
            .map_err(|e| anyhow::anyhow!("COM-Initialisierung fehlgeschlagen: {e}"))?;
        let enumerator = DeviceEnumerator::new()?;
        let collection = enumerator.get_device_collection(&Direction::Render)?;
        let default = enumerator
            .get_default_device(&Direction::Render)?
            .get_id()?;
        let mut result = vec![];
        for device in collection.into_iter().flatten() {
            let id = device.get_id()?;
            result.push(AudioEndpoint {
                name: device.get_friendlyname()?,
                is_default: id == default,
                id,
            });
        }
        Ok(result)
    }

    fn capture_loop(
        settings: AudioSettings,
        sender: mpsc::Sender<AudioChunk>,
        stop: watch::Receiver<bool>,
        started: &mut Option<tokio::sync::oneshot::Sender<std::result::Result<(), String>>>,
    ) -> Result<()> {
        use anyhow::Context;
        use wasapi::{DeviceEnumerator, Direction, StreamMode, initialize_mta};
        initialize_mta()
            .ok()
            .map_err(|e| anyhow::anyhow!("COM-Initialisierung fehlgeschlagen: {e}"))?;
        let enumerator =
            DeviceEnumerator::new().context("WASAPI-Gerätesuche konnte nicht geöffnet werden")?;
        let device = if settings.follow_default || settings.endpoint_id.is_none() {
            enumerator
                .get_default_device(&Direction::Render)
                .context("Windows-Standardausgang wurde nicht gefunden")?
        } else {
            let requested_id = settings.endpoint_id.as_deref().unwrap();
            enumerator
                .get_device_collection(&Direction::Render)
                .context("Windows-Ausgänge konnten nicht gelesen werden")?
                .into_iter()
                .flatten()
                .find(|device| device.get_id().is_ok_and(|id| id == requested_id))
                .context("Der ausgewählte Windows-Ausgang ist nicht mehr verfügbar")?
        };
        let captured_device_id = device
            .get_id()
            .context("Audio-Geräte-ID konnte nicht gelesen werden")?;
        let endpoint_name = device
            .get_friendlyname()
            .unwrap_or_else(|_| captured_device_id.clone());
        let mut client = device
            .get_iaudioclient()
            .context("WASAPI-Audioclient konnte nicht geöffnet werden")?;
        let format = client
            .get_mixformat()
            .context("Mixformat des Windows-Ausgangs konnte nicht gelesen werden")?;
        let channels = format.get_nchannels() as usize;
        let sample_rate = format.get_samplespersec();
        let sample_type = format
            .get_subformat()
            .context("Unbekanntes WASAPI-Sampleformat")?;
        let mode = StreamMode::PollingShared {
            autoconvert: false,
            buffer_duration_hns: 200_000,
        };
        // `device` is a render endpoint. Asking this client for Capture makes
        // wasapi enable AUDCLNT_STREAMFLAGS_LOOPBACK in shared mode.
        client
            .initialize_client(&format, &Direction::Capture, &mode)
            .context("WASAPI-Loopback konnte nicht initialisiert werden")?;
        let capture = client
            .get_audiocaptureclient()
            .context("WASAPI-Loopback-Client konnte nicht geöffnet werden")?;
        client
            .start_stream()
            .context("WASAPI-Loopback-Stream konnte nicht gestartet werden")?;
        tracing::info!(
            endpoint = %endpoint_name,
            sample_rate,
            channels,
            bits = format.get_bitspersample(),
            sample_type = ?sample_type,
            "WASAPI-Loopback gestartet"
        );
        if let Some(started) = started.take() {
            let _ = started.send(Ok(()));
        }
        let mut device_check = 0u16;
        let capture_started = std::time::Instant::now();
        let mut first_packet_logged = false;
        let mut first_signal_logged = false;
        let mut no_packets_reported = false;
        loop {
            if *stop.borrow() {
                break;
            }
            device_check = device_check.saturating_add(1);
            if settings.follow_default && device_check >= 200 {
                device_check = 0;
                let current = enumerator
                    .get_default_device(&Direction::Render)?
                    .get_id()?;
                if current != captured_device_id {
                    break;
                }
            }
            let mut received_packet = false;
            loop {
                let available = capture
                    .get_next_packet_size()
                    .context("Größe des nächsten WASAPI-Pakets konnte nicht gelesen werden")?
                    .unwrap_or(0);
                if available == 0 {
                    break;
                }
                received_packet = true;
                let byte_count = available as usize * format.get_blockalign() as usize;
                let mut bytes = vec![0u8; byte_count];
                let (frames, buffer_info) = capture
                    .read_from_device(&mut bytes)
                    .context("WASAPI-Audiodaten konnten nicht gelesen werden")?;
                if frames == 0 {
                    continue;
                }
                if !first_packet_logged {
                    tracing::info!(
                        frames,
                        silent = buffer_info.flags.silent,
                        "Erstes WASAPI-Paket empfangen"
                    );
                    first_packet_logged = true;
                }
                let used_bytes = frames as usize * format.get_blockalign() as usize;
                if buffer_info.flags.silent {
                    bytes[..used_bytes].fill(0);
                }
                let samples = bytes_to_f32(
                    &bytes[..used_bytes],
                    sample_type,
                    format.get_bitspersample() as usize,
                )?;
                if !first_signal_logged {
                    let peak = samples
                        .iter()
                        .map(|sample| sample.abs())
                        .fold(0.0, f32::max);
                    if peak > 0.000_001 {
                        tracing::info!(peak, "Erstes Audiosignal im WASAPI-Loopback erkannt");
                        first_signal_logged = true;
                    }
                }
                match sender.try_send(AudioChunk {
                    samples,
                    channels,
                    sample_rate,
                }) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        client.stop_stream().ok();
                        return Ok(());
                    }
                }
            }
            if !received_packet {
                if !first_packet_logged
                    && !no_packets_reported
                    && capture_started.elapsed() >= std::time::Duration::from_secs(2)
                {
                    tracing::warn!(endpoint = %endpoint_name, "WASAPI liefert keine Audiopakete");
                    no_packets_reported = true;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        client
            .stop_stream()
            .context("WASAPI-Loopback-Stream konnte nicht gestoppt werden")?;
        Ok(())
    }

    fn bytes_to_f32(
        bytes: &[u8],
        sample_type: wasapi::SampleType,
        bits: usize,
    ) -> Result<Vec<f32>> {
        match (sample_type, bits) {
            (wasapi::SampleType::Float, 32) => Ok(bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect()),
            (wasapi::SampleType::Int, 16) => Ok(bytes
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes(b.try_into().unwrap()) as f32 / i16::MAX as f32)
                .collect()),
            (wasapi::SampleType::Int, 24) => Ok(bytes
                .chunks_exact(3)
                .map(|b| {
                    let raw = ((b[2] as i32) << 24 | (b[1] as i32) << 16 | (b[0] as i32) << 8) >> 8;
                    raw as f32 / 8_388_607.0
                })
                .collect()),
            (wasapi::SampleType::Int, 32) => Ok(bytes
                .chunks_exact(4)
                .map(|b| i32::from_le_bytes(b.try_into().unwrap()) as f32 / i32::MAX as f32)
                .collect()),
            _ => anyhow::bail!("Nicht unterstütztes WASAPI-Format: {sample_type:?}/{bits} Bit"),
        }
    }
}
