use crate::colorchord::{ChromaticAnalyzer, dominant_notes};
use rustfft::{FftPlanner, num_complex::Complex};
use serde::Serialize;
use std::{collections::VecDeque, sync::Arc};

mod violin;
use violin::ViolinTracker;

pub const FFT_SIZE: usize = 4096;

pub(crate) fn pitch_midi(hz: f32) -> f32 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AudioSnapshot {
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
    pub sample_rate: u32,
    pub spectrum: Vec<f32>,
    pub chroma: [f32; 12],
    pub notes: Vec<u8>,
    pub colorchord_chroma: [f32; 12],
    pub colorchord_notes: Vec<u8>,
    pub violin_note: Option<u8>,
    pub event_id: u64,
}

const PERCUSSION_FFT_SIZE: usize = 1024;
const PERCUSSION_HOP_SIZE: usize = 256;

// One-hop confirmation adds about 5.3 ms at common sample rates. It is short
// enough for live rendering, but exposes whether a transient settles into a
// sub-bass body or develops the persistent overtones of a pitched instrument.
struct PendingBassCandidate {
    strength: f32,
    bass_power: f32,
    bass_flux: f32,
    overtone_ratio: f32,
}

// Causal, band-limited SuperFlux detector. The analysis frame is only about
// 21 ms long; zero padding refines the frequency grid without adding latency.
struct BassFluxDetector {
    sample_rate: u32,
    frame_size: usize,
    hop_size: usize,
    fft: Arc<dyn rustfft::Fft<f32>>,
    fft_buffer: Vec<Complex<f32>>,
    window: Vec<f32>,
    buffer: Vec<f32>,
    current_log_spectrum: Vec<f32>,
    previous_log_spectrum: Vec<f32>,
    flux_floor: f32,
    flux_deviation: f32,
    energy_floor: f32,
    previous_flux: f32,
    previous_bass_power: f32,
    initialized: bool,
    armed: bool,
    pending: Option<PendingBassCandidate>,
    cooldown_hops: usize,
    confidence: f32,
}

struct FastOnsetDetector {
    fast_energy: f32,
    baseline: f32,
    fast_alpha: f32,
    baseline_attack_alpha: f32,
    baseline_release_alpha: f32,
    candidate_samples: usize,
    cooldown_samples: usize,
    confidence: f32,
}

impl FastOnsetDetector {
    fn new(sample_rate: u32) -> Self {
        let fs = sample_rate.max(1) as f32;
        let alpha_for_tau = |tau_seconds: f32| 1.0 - (-1.0 / (fs * tau_seconds)).exp();
        Self {
            fast_energy: 0.0,
            baseline: 0.0,
            fast_alpha: alpha_for_tau(0.0015),
            baseline_attack_alpha: alpha_for_tau(0.080),
            baseline_release_alpha: alpha_for_tau(0.030),
            candidate_samples: 0,
            cooldown_samples: 0,
            confidence: 0.0,
        }
    }

    fn process(&mut self, samples: &[f32], sample_rate: u32, threshold: f32) -> Option<f32> {
        let mut emitted: Option<f32> = None;
        let hold_samples = ((sample_rate as f32 * 0.0015).round() as usize).max(1);
        let cooldown = ((sample_rate as f32 * 0.035).round() as usize).max(1);
        let threshold = threshold.clamp(0.05, 1.0);

        for &sample in samples {
            if self.cooldown_samples > 0 {
                self.cooldown_samples -= 1;
            }

            let energy = sample * sample;
            self.fast_energy += (energy - self.fast_energy) * self.fast_alpha;

            let alpha = if self.fast_energy > self.baseline {
                self.baseline_attack_alpha
            } else {
                self.baseline_release_alpha
            };
            self.baseline += (self.fast_energy - self.baseline) * alpha;

            let rms = self.fast_energy.sqrt();
            let rise_ratio = self.fast_energy / (self.baseline + 1.0e-9);
            let strength = ((rise_ratio - 1.55) / 4.5).clamp(0.0, 1.0);
            let candidate = rms >= 0.0015 && rise_ratio >= 1.75 && strength >= threshold;

            if candidate {
                self.candidate_samples += 1;
            } else {
                self.candidate_samples = 0;
            }

            if self.candidate_samples >= hold_samples && self.cooldown_samples == 0 {
                emitted = Some(emitted.unwrap_or(0.0).max(strength));
                self.cooldown_samples = cooldown;
                self.candidate_samples = 0;
            }

            self.confidence = strength.max(self.confidence * 0.9992);
        }

        emitted
    }
}

impl BassFluxDetector {
    fn new(sample_rate: u32) -> Self {
        // 1024 samples at 48 kHz = 21.3 ms. Scaling the power-of-two frame
        // keeps the same time resolution at 96 kHz and other common rates.
        let target_frame = (sample_rate.max(1) as f32 * (1024.0 / 48_000.0)).round() as usize;
        let frame_size = target_frame.next_power_of_two().clamp(512, 4096);
        let fft_size = frame_size * 2;
        let hop_size = (sample_rate.max(1) as f32 * (256.0 / 48_000.0))
            .round()
            .max(1.0) as usize;
        let mut planner = FftPlanner::new();

        Self {
            sample_rate,
            frame_size,
            hop_size,
            fft: planner.plan_fft_forward(fft_size),
            fft_buffer: vec![Complex::new(0.0, 0.0); fft_size],
            window: (0..frame_size)
                .map(|index| {
                    0.5 - 0.5
                        * (std::f32::consts::TAU * index as f32 / (frame_size - 1) as f32).cos()
                })
                .collect(),
            buffer: Vec::with_capacity(frame_size * 2),
            current_log_spectrum: vec![0.0; fft_size / 2],
            previous_log_spectrum: vec![0.0; fft_size / 2],
            flux_floor: 0.0,
            flux_deviation: 0.0,
            energy_floor: 0.0,
            previous_flux: 0.0,
            previous_bass_power: 0.0,
            initialized: false,
            armed: true,
            pending: None,
            cooldown_hops: 0,
            confidence: 0.0,
        }
    }

    fn push(&mut self, samples: &[f32]) -> Option<f32> {
        let mut emitted_strength: Option<f32> = None;
        self.buffer.extend_from_slice(samples);
        while self.buffer.len() >= self.frame_size {
            if let Some(strength) = self.analyze_frame() {
                emitted_strength = Some(emitted_strength.unwrap_or(0.0).max(strength));
            }
            self.buffer.drain(..self.hop_size);
        }
        emitted_strength
    }

    fn analyze_frame(&mut self) -> Option<f32> {
        self.fft_buffer.fill(Complex::new(0.0, 0.0));
        for (((sample, weight), output), log_magnitude) in self.buffer[..self.frame_size]
            .iter()
            .zip(&self.window)
            .zip(&mut self.fft_buffer[..self.frame_size])
            .zip(&mut self.current_log_spectrum[..self.frame_size])
        {
            *output = Complex::new(sample * weight, 0.0);
            *log_magnitude = 0.0;
        }
        self.fft.process(&mut self.fft_buffer);

        let hz_per_bin = self.sample_rate.max(1) as f32 / self.fft_buffer.len() as f32;
        let last_bin = ((4_000.0 / hz_per_bin).ceil() as usize)
            .min(self.current_log_spectrum.len().saturating_sub(3));
        let magnitude_scale = 4.0 / self.frame_size as f32;
        for bin in 1..=last_bin {
            let magnitude = self.fft_buffer[bin].norm() * magnitude_scale;
            self.current_log_spectrum[bin] = (1.0 + magnitude * 64.0).ln();
        }

        let mut flux_sum = [0.0f32; 4];
        let mut power_sum = [0.0f32; 4];
        let mut bins = [0usize; 4];
        let mut low_peak_power = 0.0f32;
        let mut low_peak_hz = 0.0f32;
        for bin in 1..=last_bin {
            let hz = bin as f32 * hz_per_bin;
            let band = if (28.0..82.0).contains(&hz) {
                Some(0)
            } else if (82.0..170.0).contains(&hz) {
                Some(1)
            } else if (170.0..350.0).contains(&hz) {
                Some(2)
            } else if (350.0..4_000.0).contains(&hz) {
                Some(3)
            } else {
                None
            };
            let Some(band) = band else { continue };

            // SuperFlux reference: a local maximum in the previous spectrum
            // suppresses vibrato and small pitch movements.
            let reference = self.previous_log_spectrum[bin.saturating_sub(2)..=bin + 2]
                .iter()
                .copied()
                .fold(0.0, f32::max);
            flux_sum[band] += (self.current_log_spectrum[bin] - reference).max(0.0);
            let magnitude = self.fft_buffer[bin].norm() * magnitude_scale;
            let power = magnitude * magnitude;
            power_sum[band] += power;
            if hz < 250.0 && power > low_peak_power {
                low_peak_power = power;
                low_peak_hz = hz;
            }
            bins[band] += 1;
        }
        for band in 0..4 {
            flux_sum[band] /= bins[band].max(1) as f32;
        }

        let bass_flux = flux_sum[0] * 0.58 + flux_sum[1] * 0.42;
        let reference_flux = flux_sum[2] * 0.70 + flux_sum[3] * 0.30;
        let bass_power = power_sum[0] + power_sum[1];
        let total_power = bass_power + power_sum[2] + power_sum[3];
        let bass_rms = (bass_power * 0.5).sqrt();
        let bass_share = bass_power / (total_power + 1.0e-12);
        let bass_guard_share = bass_power / (bass_power + power_sum[2] + 1.0e-12);
        let flux_share = bass_flux / (bass_flux + reference_flux * 0.65 + 1.0e-9);
        let mut overtone_power = 0.0f32;
        if low_peak_hz > 0.0 {
            for bin in 1..=last_bin {
                let hz = bin as f32 * hz_per_bin;
                if hz < low_peak_hz * 1.5 || hz > 2_000.0 {
                    continue;
                }
                let magnitude = self.fft_buffer[bin].norm() * magnitude_scale;
                let power = magnitude * magnitude;
                let harmonic = (hz / low_peak_hz).round();
                let distance = (hz - harmonic * low_peak_hz).abs();
                if harmonic >= 2.0 && distance <= hz_per_bin * 0.55 {
                    overtone_power += power;
                }
            }
        }
        let overtone_ratio = overtone_power / (bass_power + 1.0e-12);

        let onset_excess = (bass_flux - self.flux_floor - self.flux_deviation * 0.70).max(0.0);
        let onset_scale = self.flux_floor * 0.30 + self.flux_deviation * 2.5 + 0.002;
        let onset_score = (onset_excess / onset_scale).clamp(0.0, 1.0);
        let relative_energy = bass_power / (self.energy_floor + 1.0e-10);
        let energy_score = (((relative_energy - 1.25) / 5.0).clamp(0.0, 1.0) * 0.65
            + ((bass_rms - 0.0015) / 0.035).clamp(0.0, 1.0) * 0.35)
            .clamp(0.0, 1.0);
        let distribution_score = ((bass_share - 0.07) / 0.38).clamp(0.0, 1.0);
        let flux_distribution_score = ((flux_share - 0.20) / 0.65).clamp(0.0, 1.0);
        let guard_score = ((bass_guard_share - 0.50) / 0.25).clamp(0.0, 1.0);
        let strength = (onset_score
            * (0.35 + energy_score * 0.65)
            * (0.20 + distribution_score * 0.80)
            * (0.20 + flux_distribution_score * 0.80)
            * guard_score
            * 1.35)
            .clamp(0.0, 1.0);

        if self.cooldown_hops > 0 {
            self.cooldown_hops -= 1;
        }
        let rising = bass_flux >= self.previous_flux * 0.92;
        let power_rising = bass_power > self.previous_bass_power * 1.04 + 1.0e-9;
        let candidate = self.initialized
            && onset_score >= 0.20
            && bass_rms >= 0.0015
            && bass_share >= 0.12
            && bass_guard_share >= 0.65
            && flux_share >= 0.30
            && low_peak_hz <= 170.0
            && rising
            && power_rising
            && strength >= 0.08;
        if onset_score < 0.08 {
            self.armed = true;
        }
        let emitted = if let Some(pending) = self.pending.take() {
            let power_growth = bass_power / (pending.bass_power + 1.0e-12);
            let flux_growth = bass_flux / (pending.bass_flux + 1.0e-9);
            let overtone_drop = pending.overtone_ratio - overtone_ratio;
            // An 808-like onset stays overtone-poor and its flux falls quickly.
            // A kick-like transient can start spectrally smeared, but must settle
            // strongly during the confirmation hop. Piano, bells, and bowed
            // strings instead keep or rebuild their overtone structure.
            let clean_sub_onset =
                pending.overtone_ratio <= 0.12 && overtone_ratio <= 0.08 && flux_growth <= 0.25;
            let settling_transient = pending.overtone_ratio >= 0.35
                && overtone_ratio <= 0.22
                && overtone_drop >= 0.16
                && flux_growth <= 2.0;
            let confirmed = power_growth >= 1.15 && (clean_sub_onset || settling_transient);
            if confirmed && self.cooldown_hops == 0 {
                self.cooldown_hops = ((self.sample_rate as f32 * 0.085 / self.hop_size as f32)
                    .round() as usize)
                    .max(1);
                self.armed = false;
                Some(pending.strength.max(strength).clamp(0.0, 1.0))
            } else {
                None
            }
        } else {
            None
        };
        if emitted.is_none() && candidate && self.armed && self.cooldown_hops == 0 {
            self.pending = Some(PendingBassCandidate {
                strength,
                bass_power,
                bass_flux,
                overtone_ratio,
            });
        }

        let displayed_strength = emitted.unwrap_or(strength * 0.25);
        self.confidence = displayed_strength.max(self.confidence * 0.84);
        let flux_alpha = if bass_flux > self.flux_floor {
            0.015
        } else {
            0.10
        };
        self.flux_floor += (bass_flux - self.flux_floor) * flux_alpha;
        let deviation = (bass_flux - self.flux_floor).abs();
        self.flux_deviation += (deviation - self.flux_deviation) * 0.04;
        let energy_alpha = if bass_power > self.energy_floor {
            0.006
        } else {
            0.08
        };
        self.energy_floor += (bass_power - self.energy_floor) * energy_alpha;
        self.previous_flux = bass_flux;
        self.previous_bass_power = bass_power;
        self.previous_log_spectrum
            .copy_from_slice(&self.current_log_spectrum);
        self.initialized = true;

        emitted
    }
}

struct BeatTracker {
    sample_rate: u32,
    hop_size: usize,
    history: VecDeque<f32>,
    frame: u64,
    frames_until_estimate: usize,
    period_frames: f32,
    next_tick_frame: f64,
    next_tick_position: u8,
    locked: bool,
    bpm: f32,
    confidence: f32,
    strength: f32,
    event_id: u64,
    tick: u8,
    auto_division: u8,
    auto_candidate: u8,
    auto_candidate_beats: u8,
    grid_activity: [f32; 4],
    activity_peak: f32,
    level_floor: f32,
    level_peak: f32,
    level_initialized: bool,
    quiet_frames: usize,
}

impl BeatTracker {
    fn new(sample_rate: u32, hop_size: usize) -> Self {
        Self {
            sample_rate,
            hop_size: hop_size.max(1),
            history: VecDeque::new(),
            frame: 0,
            frames_until_estimate: 0,
            period_frames: 0.0,
            next_tick_frame: 0.0,
            next_tick_position: 0,
            locked: false,
            bpm: 0.0,
            confidence: 0.0,
            strength: 0.0,
            event_id: 0,
            tick: 0,
            auto_division: 1,
            auto_candidate: 1,
            auto_candidate_beats: 0,
            grid_activity: [0.0; 4],
            activity_peak: 0.0,
            level_floor: 0.0,
            level_peak: 0.000_01,
            level_initialized: false,
            quiet_frames: 0,
        }
    }

    fn hop_seconds(&self) -> f32 {
        self.hop_size as f32 / self.sample_rate.max(1) as f32
    }

    fn process(&mut self, onset: f32, rms: f32) {
        self.frame = self.frame.saturating_add(1);
        let onset = onset.clamp(0.0, 1.0);
        self.history.push_back(onset);
        let max_history = (8.0 / self.hop_seconds()).round().max(1.0) as usize;
        while self.history.len() > max_history {
            self.history.pop_front();
        }

        if !self.level_initialized {
            self.level_floor = rms;
            self.level_peak = rms.max(0.000_01);
            self.level_initialized = true;
        }
        let floor_alpha = if rms < self.level_floor { 0.08 } else { 0.002 };
        self.level_floor += (rms - self.level_floor) * floor_alpha;
        self.level_peak = rms
            .max(self.level_peak * 0.997)
            .max(self.level_floor + 0.000_01);
        let level_strength = ((rms - self.level_floor)
            / (self.level_peak - self.level_floor).max(0.000_01))
        .clamp(0.0, 1.0);
        let activity = onset.max(level_strength * 0.55);
        let activity_decay = (-self.hop_seconds() / 0.035).exp();
        self.activity_peak = activity.max(self.activity_peak * activity_decay);

        if onset > 0.05 || rms > self.level_floor + 0.000_5 {
            self.quiet_frames = 0;
        } else {
            self.quiet_frames = self.quiet_frames.saturating_add(1);
        }
        if self.quiet_frames as f32 * self.hop_seconds() > 0.75 {
            self.confidence *= 0.98;
        }

        if self.frames_until_estimate == 0 {
            self.update_tempo();
            self.frames_until_estimate = (0.25 / self.hop_seconds()).round().max(1.0) as usize;
        } else {
            self.frames_until_estimate -= 1;
        }

        if !self.locked || self.period_frames <= 0.0 {
            return;
        }
        let tick_interval = self.period_frames as f64 / 4.0;
        while self.frame as f64 >= self.next_tick_frame {
            let position = self.next_tick_position;
            self.tick = position;
            self.event_id = self.event_id.wrapping_add(1).max(1);
            self.strength = ((self.activity_peak * 0.72 + level_strength * 0.28) * self.confidence)
                .clamp(0.0, 1.0);
            self.grid_activity[position as usize] =
                self.grid_activity[position as usize] * 0.72 + self.activity_peak * 0.28;
            if position == 0 {
                self.update_auto_division();
            }
            self.next_tick_position = (position + 1) % 4;
            self.next_tick_frame += tick_interval;
        }
    }

    fn update_tempo(&mut self) {
        let minimum_history = (2.0 / self.hop_seconds()).round() as usize;
        let peak_count = self.history.iter().filter(|&&value| value >= 0.20).count();
        if self.history.len() < minimum_history || peak_count < 4 {
            return;
        }
        let values: Vec<f32> = self.history.iter().copied().collect();
        let min_lag = (60.0 / (220.0 * self.hop_seconds())).round().max(2.0) as usize;
        let max_lag = (60.0 / (60.0 * self.hop_seconds())).round() as usize;
        let mut best_lag = 0usize;
        let mut best_score = 0.0f32;
        for lag in min_lag..=max_lag.min(values.len() / 2) {
            let score = normalized_autocorrelation(&values, lag)
                + normalized_autocorrelation(&values, lag * 2) * 0.45
                + normalized_autocorrelation(&values, lag * 3) * 0.20;
            // Prefer the faster grid when half- and double-time scores are
            // effectively tied. Missing intermediate onsets still favor the
            // slower, genuinely supported candidate.
            if score > best_score * 1.02 || (best_lag == 0 && score > best_score) {
                best_score = score;
                best_lag = lag;
            }
        }
        // Autocorrelation often reports half-time for music with equally strong
        // alternating beats. Promote to the faster pulse only when the half-lag
        // itself has substantial direct support; this keeps genuine slow music
        // at its original tempo.
        loop {
            let half = best_lag as f32 * 0.5;
            let candidates = [half.floor() as usize, half.ceil() as usize];
            let Some((faster_lag, faster_correlation)) = candidates
                .into_iter()
                .filter(|&lag| lag >= min_lag)
                .map(|lag| (lag, normalized_autocorrelation(&values, lag)))
                .max_by(|left, right| left.1.total_cmp(&right.1))
            else {
                break;
            };
            let direct = normalized_autocorrelation(&values, best_lag);
            if faster_correlation < direct * 0.70 {
                break;
            }
            best_lag = faster_lag;
            best_score = faster_correlation
                + normalized_autocorrelation(&values, best_lag * 2) * 0.45
                + normalized_autocorrelation(&values, best_lag * 3) * 0.20;
        }
        if best_lag == 0 || best_score < 0.22 {
            self.confidence *= 0.9;
            return;
        }

        let measured_bpm = 60.0 / (best_lag as f32 * self.hop_seconds());
        let measured_confidence = ((best_score - 0.18) / 0.90).clamp(0.0, 1.0);
        let anchor = strongest_phase_anchor(&values, best_lag, self.frame);
        if !self.locked {
            self.period_frames = best_lag as f32;
            self.bpm = measured_bpm;
            self.confidence = measured_confidence;
            self.next_tick_frame = anchor + self.period_frames as f64;
            self.next_tick_position = 0;
            self.locked = true;
            return;
        }

        self.bpm += (measured_bpm - self.bpm) * 0.12;
        self.period_frames = 60.0 / (self.bpm * self.hop_seconds());
        self.confidence += (measured_confidence - self.confidence) * 0.18;
        let tick_interval = self.period_frames as f64 / 4.0;
        let predicted_next_base = if self.next_tick_position == 0 {
            self.next_tick_frame
        } else {
            self.next_tick_frame + (4 - self.next_tick_position) as f64 * tick_interval
        };
        let mut desired_next_base = anchor;
        while desired_next_base <= self.frame as f64 {
            desired_next_base += self.period_frames as f64;
        }
        let mut phase_error = desired_next_base - predicted_next_base;
        let period = self.period_frames as f64;
        phase_error -= (phase_error / period).round() * period;
        self.next_tick_frame += phase_error.clamp(-tick_interval, tick_interval) * 0.18;
    }

    fn update_auto_division(&mut self) {
        let base = self.grid_activity[0].max(0.05);
        let quarter = self.grid_activity[1].max(self.grid_activity[3]);
        let half = self.grid_activity[2];
        let desired = if quarter >= 0.24 && quarter >= base * 0.34 {
            4
        } else if half >= 0.22 && half >= base * 0.32 {
            2
        } else {
            1
        };
        if desired == self.auto_candidate {
            self.auto_candidate_beats = self.auto_candidate_beats.saturating_add(1);
        } else {
            self.auto_candidate = desired;
            self.auto_candidate_beats = 1;
        }
        if self.auto_candidate_beats >= 3 {
            self.auto_division = desired;
        }
        for activity in &mut self.grid_activity {
            *activity *= 0.94;
        }
    }
}

fn normalized_autocorrelation(values: &[f32], lag: usize) -> f32 {
    if lag == 0 || lag >= values.len() {
        return 0.0;
    }
    let mut product = 0.0;
    let mut left_energy = 0.0;
    let mut right_energy = 0.0;
    for index in lag..values.len() {
        let left = values[index];
        let center = index - lag;
        let start = center.saturating_sub(1);
        let end = (center + 1).min(values.len() - 1);
        let right = values[start..=end].iter().copied().fold(0.0, f32::max);
        product += left * right;
        left_energy += left * left;
        right_energy += right * right;
    }
    product / (left_energy * right_energy).sqrt().max(1.0e-9)
}

fn strongest_phase_anchor(values: &[f32], period: usize, current_frame: u64) -> f64 {
    let mut phase_scores = vec![0.0f32; period.max(1)];
    for (index, &value) in values.iter().enumerate() {
        let recency = 0.55 + 0.45 * index as f32 / values.len().max(1) as f32;
        let weighted = value * value * recency;
        let phase = index % period;
        phase_scores[phase] += weighted;
        phase_scores[(phase + period - 1) % period] += weighted * 0.35;
        phase_scores[(phase + 1) % period] += weighted * 0.35;
    }
    let best_phase = phase_scores
        .iter()
        .enumerate()
        .max_by(|left, right| left.1.total_cmp(right.1))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let start_frame = current_frame
        .saturating_add(1)
        .saturating_sub(values.len() as u64);
    let mut anchor = start_frame as f64 + best_phase as f64;
    while anchor + period as f64 <= current_frame as f64 {
        anchor += period as f64;
    }
    anchor
}

#[derive(Default)]
struct PercussionSnapshot {
    bass_confidence: f32,
    drum_confidence: f32,
    bass_strength: f32,
    drum_strength: f32,
    bass_event_id: u64,
    drum_event_id: u64,
}

struct PendingDrum {
    hops_remaining: usize,
    onset_salience: f32,
    broadband_score: f32,
}

struct PercussionDetector {
    sample_rate: u32,
    buffer: Vec<f32>,
    fft: Arc<dyn rustfft::Fft<f32>>,
    fft_buffer: Vec<Complex<f32>>,
    window: Vec<f32>,
    previous: Vec<f32>,
    bass: BassFluxDetector,
    beat: BeatTracker,
    onset_mean: f32,
    onset_peak: f32,
    initialized: bool,
    pending_drum: Option<PendingDrum>,
    drum_cooldown: usize,
    state: PercussionSnapshot,
}

impl PercussionDetector {
    fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::new();
        Self {
            sample_rate,
            buffer: Vec::with_capacity(PERCUSSION_FFT_SIZE * 2),
            fft: planner.plan_fft_forward(PERCUSSION_FFT_SIZE),
            fft_buffer: vec![Complex::new(0.0, 0.0); PERCUSSION_FFT_SIZE],
            window: (0..PERCUSSION_FFT_SIZE)
                .map(|i| {
                    0.5 - 0.5
                        * (std::f32::consts::TAU * i as f32 / (PERCUSSION_FFT_SIZE - 1) as f32)
                            .cos()
                })
                .collect(),
            previous: vec![0.0; PERCUSSION_FFT_SIZE / 2],
            bass: BassFluxDetector::new(sample_rate),
            beat: BeatTracker::new(sample_rate, PERCUSSION_HOP_SIZE),
            onset_mean: 0.0,
            onset_peak: 0.000_01,
            initialized: false,
            pending_drum: None,
            drum_cooldown: 0,
            state: PercussionSnapshot::default(),
        }
    }

    fn push(&mut self, samples: &[f32]) {
        if let Some(strength) = self.bass.push(samples) {
            self.state.bass_event_id = self.state.bass_event_id.wrapping_add(1).max(1);
            self.state.bass_strength = strength;
            self.state.bass_confidence = strength.max(self.state.bass_confidence);
        } else {
            self.state.bass_confidence = self.bass.confidence;
        }

        self.buffer.extend_from_slice(samples);
        while self.buffer.len() >= PERCUSSION_FFT_SIZE {
            self.analyze_window();
            self.buffer.drain(..PERCUSSION_HOP_SIZE);
        }
    }

    fn analyze_window(&mut self) {
        for ((sample, weight), output) in self.buffer[..PERCUSSION_FFT_SIZE]
            .iter()
            .zip(&self.window)
            .zip(&mut self.fft_buffer)
        {
            *output = Complex::new(sample * weight, 0.0);
        }
        self.fft.process(&mut self.fft_buffer);

        let hz_per_bin = self.sample_rate as f32 / PERCUSSION_FFT_SIZE as f32;
        let mut flux = [0.0f32; 3];
        let mut energy = [0.0f32; 3];
        let mut bins = [0usize; 3];
        let mut active_bins = [0usize; 3];
        let mut flatness_sum = 0.0f32;
        let mut flatness_log_sum = 0.0f32;
        let mut flatness_bins = 0usize;
        let mut spectral_max = 0.0f32;
        for bin in 1..self.previous.len() {
            let hz = bin as f32 * hz_per_bin;
            let band = if (35.0..160.0).contains(&hz) {
                Some(0)
            } else if (160.0..1_500.0).contains(&hz) {
                Some(1)
            } else if (1_500.0..6_000.0).contains(&hz) {
                Some(2)
            } else {
                None
            };
            let linear_magnitude = self.fft_buffer[bin].norm() * 2.0 / PERCUSSION_FFT_SIZE as f32;
            let magnitude = (1.0 + linear_magnitude * 32.0).ln();
            if let Some(band) = band {
                let reference = self.previous[bin - 1]
                    .max(self.previous[bin])
                    .max(self.previous.get(bin + 1).copied().unwrap_or_default());
                let increase = (magnitude - reference).max(0.0);
                flux[band] += increase;
                energy[band] += magnitude;
                bins[band] += 1;
                if increase > 0.018 && magnitude > 0.025 {
                    active_bins[band] += 1;
                }
                if band > 0 {
                    flatness_sum += linear_magnitude;
                    flatness_log_sum += (linear_magnitude + 1.0e-9).ln();
                    flatness_bins += 1;
                    spectral_max = spectral_max.max(linear_magnitude);
                }
            }
            self.previous[bin] = magnitude;
        }
        for band in 0..3 {
            flux[band] /= bins[band].max(1) as f32;
            energy[band] /= bins[band].max(1) as f32;
        }

        let total_flux = flux.iter().sum::<f32>();
        let onset_raw = flux[0] * 0.7 + flux[1] * 0.85 + flux[2] * 0.55;
        let onset_salience = adaptive_salience(
            onset_raw,
            &mut self.onset_mean,
            &mut self.onset_peak,
            self.initialized,
        );
        self.initialized = true;

        let hop = &self.buffer[PERCUSSION_FFT_SIZE - PERCUSSION_HOP_SIZE..PERCUSSION_FFT_SIZE];
        let hop_rms = (hop.iter().map(|sample| sample * sample).sum::<f32>()
            / PERCUSSION_HOP_SIZE as f32)
            .sqrt();
        let hop_peak = hop.iter().map(|sample| sample.abs()).fold(0.0, f32::max);
        let crest = hop_peak / hop_rms.max(0.000_01);
        self.beat.process(onset_salience, hop_rms);
        let transient_bins = active_bins[1] + active_bins[2];
        let transient_density = transient_bins as f32 / (bins[1] + bins[2]).max(1) as f32;
        let spectral_flatness = if flatness_bins == 0 {
            0.0
        } else {
            let arithmetic = flatness_sum / flatness_bins as f32;
            (flatness_log_sum / flatness_bins as f32).exp() / arithmetic.max(1.0e-9)
        };
        let spectral_crest = if flatness_bins == 0 {
            f32::INFINITY
        } else {
            spectral_max / (flatness_sum / flatness_bins as f32).max(1.0e-9)
        };

        // bass_event_id/bass_strength are generated by BassFluxDetector in push().
        // The FFT path below is reserved for slower snare/percussion classification.
        self.state.drum_confidence *= 0.9;

        self.drum_cooldown = self.drum_cooldown.saturating_sub(1);
        let cooldown_hops = ((self.sample_rate as f32 * 0.075 / PERCUSSION_HOP_SIZE as f32).round()
            as usize)
            .max(1);

        if let Some(pending) = &mut self.pending_drum {
            pending.hops_remaining = pending.hops_remaining.saturating_sub(1);
            if pending.hops_remaining == 0 {
                let noise_score = ((spectral_flatness - 0.2) / 0.5).clamp(0.0, 1.0)
                    * ((18.0 - spectral_crest) / 14.0).clamp(0.0, 1.0);
                let drum_score = pending.onset_salience * pending.broadband_score * noise_score;
                if drum_score >= 0.1 && self.drum_cooldown == 0 {
                    self.state.drum_event_id = self.state.drum_event_id.wrapping_add(1).max(1);
                    self.state.drum_strength = drum_score;
                    self.state.drum_confidence = drum_score;
                    self.drum_cooldown = cooldown_hops;
                }
                self.pending_drum = None;
            }
        } else {
            let broadband_ratio = (flux[1] + flux[2]) / total_flux.max(1.0e-7);
            let broadband_score = ((broadband_ratio - 0.42) / 0.45).clamp(0.0, 1.0);
            if onset_salience >= 0.18
                && broadband_score > 0.05
                && transient_density >= 0.035
                && crest >= 1.25
            {
                let confirmation_hops = ((self.sample_rate as f32 * 0.045
                    / PERCUSSION_HOP_SIZE as f32)
                    .round() as usize)
                    .max(1);
                self.pending_drum = Some(PendingDrum {
                    hops_remaining: confirmation_hops,
                    onset_salience,
                    broadband_score,
                });
            }
        }
    }
}

fn adaptive_salience(raw: f32, mean: &mut f32, peak: &mut f32, initialized: bool) -> f32 {
    if !initialized {
        *mean = raw;
        *peak = raw.max(0.000_01);
        return 0.0;
    }
    let excess = (raw - *mean * 1.35).max(0.0);
    *mean = *mean * 0.985 + raw * 0.015;
    *peak = (*peak * 0.94).max(excess).max(0.000_01);
    (excess / *peak).clamp(0.0, 1.0)
}

impl AudioSnapshot {
    pub fn band_level(&self, low_hz: f32, high_hz: f32) -> f32 {
        if self.spectrum.is_empty() || self.sample_rate == 0 {
            return 0.0;
        }
        let hz_per_bin = self.sample_rate as f32 / FFT_SIZE as f32;
        let lo = ((low_hz / hz_per_bin).floor() as usize)
            .max(1)
            .min(self.spectrum.len() - 1);
        let hi = ((high_hz / hz_per_bin).ceil() as usize)
            .max(lo + 1)
            .min(self.spectrum.len());
        let mean = self.spectrum[lo..hi].iter().map(|v| v * v).sum::<f32>() / (hi - lo) as f32;
        mean.sqrt().clamp(0.0, 1.0)
    }

    pub fn frequency_level(&self, hz: f32) -> f32 {
        if self.spectrum.is_empty() || self.sample_rate == 0 {
            return 0.0;
        }
        let bin = (hz * FFT_SIZE as f32 / self.sample_rate as f32).round() as usize;
        self.spectrum.get(bin).copied().unwrap_or_default()
    }
}

pub struct Analyzer {
    sample_rate: u32,
    buffer: Vec<f32>,
    fft: Arc<dyn rustfft::Fft<f32>>,
    fft_buffer: Vec<Complex<f32>>,
    hann_window: Vec<f32>,
    log_spectrum: Vec<f32>,
    previous_log_spectrum: Vec<f32>,
    flux_peak: f32,
    flux_mean: f32,
    flux_initialized: bool,
    pending_notes: bool,
    colorchord: ChromaticAnalyzer,
    event_id: u64,
    fast_onset: FastOnsetDetector,
    percussion: PercussionDetector,
    violin: Option<ViolinTracker>,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::new();
        Self {
            sample_rate,
            buffer: Vec::with_capacity(FFT_SIZE * 2),
            fft: planner.plan_fft_forward(FFT_SIZE),
            fft_buffer: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            hann_window: (0..FFT_SIZE)
                .map(|index| {
                    0.5 - 0.5 * (std::f32::consts::TAU * index as f32 / (FFT_SIZE - 1) as f32).cos()
                })
                .collect(),
            log_spectrum: vec![0.0; FFT_SIZE / 2],
            previous_log_spectrum: vec![0.0; FFT_SIZE / 2],
            flux_peak: 0.0,
            flux_mean: 0.0,
            flux_initialized: false,
            pending_notes: false,
            colorchord: ChromaticAnalyzer::default(),
            event_id: 0,
            fast_onset: FastOnsetDetector::new(sample_rate),
            percussion: PercussionDetector::new(sample_rate),
            violin: None,
        }
    }

    pub fn set_violin_tracking(&mut self, enabled: bool) {
        if enabled {
            self.violin
                .get_or_insert_with(|| ViolinTracker::new(self.sample_rate));
        } else {
            self.violin = None;
        }
    }

    pub fn reset_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate;
        self.buffer.clear();
        self.fft_buffer.fill(Complex::new(0.0, 0.0));
        self.log_spectrum.fill(0.0);
        self.previous_log_spectrum.fill(0.0);
        self.flux_peak = 0.0;
        self.flux_mean = 0.0;
        self.flux_initialized = false;
        self.pending_notes = false;
        self.colorchord.reset();
        self.event_id = 0;
        self.fast_onset = FastOnsetDetector::new(sample_rate);
        self.percussion = PercussionDetector::new(sample_rate);
        if self.violin.is_some() {
            self.violin = Some(ViolinTracker::new(sample_rate));
        }
    }

    pub fn push(&mut self, mono: &[f32], onset_threshold: f32) -> Option<AudioSnapshot> {
        let violin_note = self.violin.as_mut().and_then(|tracker| tracker.push(mono));
        self.percussion.push(mono);
        if self
            .fast_onset
            .process(mono, self.sample_rate, onset_threshold)
            .is_some()
        {
            self.event_id = self.event_id.wrapping_add(1).max(1);
            self.pending_notes = true;
        }
        self.buffer.extend_from_slice(mono);
        if self.buffer.len() < FFT_SIZE {
            return None;
        }
        let offset = self.buffer.len() - FFT_SIZE;
        let window = &self.buffer[offset..];
        let level = (window.iter().map(|v| v * v).sum::<f32>() / FFT_SIZE as f32)
            .sqrt()
            .clamp(0.0, 1.0);
        for ((&sample, &hann), complex) in window
            .iter()
            .zip(&self.hann_window)
            .zip(&mut self.fft_buffer)
        {
            *complex = Complex::new(sample * hann, 0.0);
        }
        let colorchord_chroma = self.colorchord.analyze(window, self.sample_rate);
        self.fft.process(&mut self.fft_buffer);
        let spectrum: Vec<f32> = self.fft_buffer[..FFT_SIZE / 2]
            .iter()
            .map(|c| (c.norm() * 2.0 / FFT_SIZE as f32 * 4.0).clamp(0.0, 1.0))
            .collect();
        for (output, magnitude) in self.log_spectrum.iter_mut().zip(&spectrum) {
            *output = (1.0 + magnitude * 32.0).ln();
        }
        let hz_per_bin = self.sample_rate as f32 / FFT_SIZE as f32;
        let first_flux_bin = (40.0 / hz_per_bin).ceil() as usize;
        let last_flux_bin = ((8_000.0 / hz_per_bin).floor() as usize)
            .min(self.log_spectrum.len().saturating_sub(2));
        let mut flux = 0.0;
        let mut flux_bins = 0usize;
        for (bin, magnitude) in self
            .log_spectrum
            .iter()
            .enumerate()
            .take(last_flux_bin + 1)
            .skip(first_flux_bin.max(1))
        {
            let reference = self.previous_log_spectrum[bin - 1]
                .max(self.previous_log_spectrum[bin])
                .max(self.previous_log_spectrum[bin + 1]);
            let increase = (*magnitude - reference).max(0.0);
            flux += increase;
            flux_bins += 1;
        }
        flux /= flux_bins.max(1) as f32;
        let spectral_onset_strength = if self.flux_initialized {
            self.flux_mean = self.flux_mean * 0.97 + flux * 0.03;
            let excess = (flux - self.flux_mean).max(0.0);
            self.flux_peak = (self.flux_peak * 0.94).max(excess).max(0.000_01);
            if level >= 0.003 {
                (excess / self.flux_peak).clamp(0.0, 1.0)
            } else {
                0.0
            }
        } else {
            self.flux_initialized = true;
            self.flux_mean = flux;
            self.flux_peak = flux.max(0.000_01);
            0.0
        };
        self.previous_log_spectrum.clone_from(&self.log_spectrum);
        let mut chroma = [0.0f32; 12];
        for bin in 2..spectrum.len() - 1 {
            let magnitude = spectrum[bin];
            let hz = bin as f32 * hz_per_bin;
            if !(55.0..=4_200.0).contains(&hz)
                || magnitude < 0.002
                || magnitude < spectrum[bin - 1]
                || magnitude < spectrum[bin + 1]
            {
                continue;
            }
            let midi = pitch_midi(hz);
            let pitch = midi.rem_euclid(12.0);
            let lower = pitch.floor() as usize % 12;
            let fraction = pitch.fract();
            let weight = magnitude.powf(1.5) / (hz / 55.0).sqrt();
            chroma[lower] += weight * (1.0 - fraction);
            chroma[(lower + 1) % 12] += weight * fraction;
        }
        let max_chroma = chroma.iter().copied().fold(0.0, f32::max);
        if max_chroma > 0.0 {
            for c in &mut chroma {
                *c /= max_chroma;
            }
        }
        let onset_strength = self
            .fast_onset
            .confidence
            .max(spectral_onset_strength * 0.60)
            .clamp(0.0, 1.0);
        let emit_notes = self.pending_notes;
        self.pending_notes = false;
        let notes = if emit_notes {
            let mut ranked: Vec<_> = chroma
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, v)| *v >= 0.42)
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            ranked.into_iter().take(3).map(|(n, _)| n as u8).collect()
        } else {
            vec![]
        };
        let colorchord_notes = if emit_notes {
            dominant_notes(&colorchord_chroma, 0.24, 4)
        } else {
            vec![]
        };
        // Keep 4095 samples so, after the initial FFT warm-up, every non-empty
        // input packet can publish the newest fast bass_event_id immediately.
        // This intentionally favors LED latency over reducing FFT call frequency.
        let retained = FFT_SIZE - 1;
        let drain = self.buffer.len().saturating_sub(retained);
        self.buffer.drain(..drain);
        Some(AudioSnapshot {
            level,
            onset_strength,
            bass_confidence: self.percussion.state.bass_confidence,
            drum_confidence: self.percussion.state.drum_confidence,
            bass_strength: self.percussion.state.bass_strength,
            drum_strength: self.percussion.state.drum_strength,
            bass_event_id: self.percussion.state.bass_event_id,
            drum_event_id: self.percussion.state.drum_event_id,
            beat_bpm: self.percussion.beat.bpm,
            beat_confidence: self.percussion.beat.confidence,
            beat_strength: self.percussion.beat.strength,
            beat_event_id: self.percussion.beat.event_id,
            beat_tick: self.percussion.beat.tick,
            beat_auto_division: self.percussion.beat.auto_division,
            sample_rate: self.sample_rate,
            spectrum,
            chroma,
            notes,
            colorchord_chroma,
            colorchord_notes,
            violin_note,
            event_id: self.event_id,
        })
    }
}

pub fn downmix_interleaved(input: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return input.to_vec();
    }
    input
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect()
}

pub fn apply_input_gain(samples: &mut [f32], gain: f32) {
    for sample in samples {
        *sample *= gain;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence_then_hit(sample_rate: u32, hit: &[f32], chunks: &[usize]) -> PercussionDetector {
        let mut detector = PercussionDetector::new(sample_rate);
        let mut samples = vec![0.0; PERCUSSION_FFT_SIZE * 2];
        samples.extend_from_slice(hit);
        let mut offset = 0;
        let mut chunk_index = 0;
        while offset < samples.len() {
            let size = chunks[chunk_index % chunks.len()].min(samples.len() - offset);
            detector.push(&samples[offset..offset + size]);
            offset += size;
            chunk_index += 1;
        }
        detector
    }

    fn bass_pulse(sample_rate: u32) -> Vec<f32> {
        (0..(sample_rate / 12) as usize)
            .map(|i| {
                let time = i as f32 / sample_rate as f32;
                let frequency = 105.0 - 48.0 * (time * 12.0).clamp(0.0, 1.0);
                (std::f32::consts::TAU * frequency * time).sin() * (-time * 38.0).exp() * 0.9
            })
            .collect()
    }

    fn snare(sample_rate: u32) -> Vec<f32> {
        let mut seed = 0x1234_5678u32;
        let mut previous = 0.0;
        (0..(sample_rate / 16) as usize)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
                let high_pass = noise - previous * 0.82;
                previous = noise;
                high_pass * (-(i as f32 / sample_rate as f32) * 48.0).exp() * 0.55
            })
            .collect()
    }

    fn vocal(sample_rate: u32, seconds: f32) -> Vec<f32> {
        let length = (sample_rate as f32 * seconds) as usize;
        (0..length)
            .map(|i| {
                let time = i as f32 / sample_rate as f32;
                let syllable = (time % 0.32) / 0.32;
                let envelope = (std::f32::consts::PI * syllable).sin().powi(2);
                let fundamental = 185.0 + (std::f32::consts::TAU * 4.7 * time).sin() * 3.0;
                let mut sample = 0.0;
                for harmonic in 1..=9 {
                    let hz = fundamental * harmonic as f32;
                    let formant = (-((hz - 760.0) / 620.0).powi(2)).exp()
                        + 0.55 * (-((hz - 1_650.0) / 850.0).powi(2)).exp();
                    sample += (std::f32::consts::TAU * hz * time).sin() * formant / harmonic as f32;
                }
                sample * envelope * 0.24
            })
            .collect()
    }

    fn violin(sample_rate: u32, seconds: f32) -> Vec<f32> {
        let length = (sample_rate as f32 * seconds) as usize;
        let mut phase = 0.0f32;
        (0..length)
            .map(|i| {
                let time = i as f32 / sample_rate as f32;
                let bow_phase = (time % 0.42) / 0.42;
                let bow_envelope =
                    (bow_phase / 0.045).min(1.0) * ((1.0 - bow_phase) / 0.08).clamp(0.0, 1.0);
                let fundamental = 880.0 + (std::f32::consts::TAU * 5.8 * time).sin() * 16.0;
                phase += std::f32::consts::TAU * fundamental / sample_rate as f32;
                let sample = (1..=10)
                    .map(|harmonic| (phase * harmonic as f32).sin() / (harmonic as f32).powf(1.25))
                    .sum::<f32>();
                sample * bow_envelope * 0.22
            })
            .collect()
    }

    fn piano(sample_rate: u32, seconds: f32) -> Vec<f32> {
        let length = (sample_rate as f32 * seconds) as usize;
        let frequencies = [523.25, 659.25, 783.99, 1_046.5];
        let mut noise_seed = 0x9e37_79b9u32;
        (0..length)
            .map(|i| {
                let time = i as f32 / sample_rate as f32;
                let note_index = (time / 0.28) as usize;
                let note_time = time % 0.28;
                let fundamental = frequencies[note_index % frequencies.len()];
                let envelope = (note_time / 0.003).min(1.0) * (-note_time * 3.2).exp();
                let harmonic = (1..=12)
                    .map(|partial| {
                        let stretched = partial as f32 * (1.0 + partial as f32 * 0.000_12);
                        (std::f32::consts::TAU * fundamental * stretched * note_time).sin()
                            / (partial as f32).powf(1.15)
                    })
                    .sum::<f32>();
                noise_seed = noise_seed
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223);
                let hammer_noise = if note_time < 0.008 {
                    ((noise_seed as f32 / u32::MAX as f32) * 2.0 - 1.0)
                        * (1.0 - note_time / 0.008)
                        * 0.12
                } else {
                    0.0
                };
                harmonic * envelope * 0.2 + hammer_noise
            })
            .collect()
    }

    fn low_pitched_instrument(sample_rate: u32, kind: &str) -> Vec<f32> {
        let seconds = 1.6;
        let length = (sample_rate as f32 * seconds) as usize;
        (0..length)
            .map(|index| {
                let time = index as f32 / sample_rate as f32;
                let note_time = time % 0.40;
                let note = (time / 0.40) as usize;
                let fundamental = [65.41, 82.41, 98.0, 73.42][note % 4];
                match kind {
                    "piano" => {
                        let envelope = (note_time / 0.002).min(1.0) * (-note_time * 3.8).exp();
                        (1..=10)
                            .map(|partial| {
                                let stretched = partial as f32
                                    * (1.0 + partial as f32 * partial as f32 * 0.000_18);
                                (std::f32::consts::TAU * fundamental * stretched * note_time).sin()
                                    / (partial as f32).powf(1.08)
                            })
                            .sum::<f32>()
                            * envelope
                            * 0.20
                    }
                    "bell" => {
                        let envelope = (note_time / 0.0015).min(1.0) * (-note_time * 2.1).exp();
                        [1.0, 2.04, 2.76, 4.13, 5.42, 6.79]
                            .iter()
                            .enumerate()
                            .map(|(partial, ratio)| {
                                (std::f32::consts::TAU * fundamental * ratio * note_time).sin()
                                    / (partial + 1) as f32
                            })
                            .sum::<f32>()
                            * envelope
                            * 0.20
                    }
                    "cello" => {
                        let envelope = (note_time / 0.025).min(1.0)
                            * ((0.40 - note_time) / 0.06).clamp(0.0, 1.0);
                        let vibrato = 1.0 + 0.006 * (std::f32::consts::TAU * 5.2 * note_time).sin();
                        (1..=12)
                            .map(|partial| {
                                (std::f32::consts::TAU
                                    * fundamental
                                    * vibrato
                                    * partial as f32
                                    * note_time)
                                    .sin()
                                    / partial as f32
                            })
                            .sum::<f32>()
                            * envelope
                            * 0.16
                    }
                    _ => unreachable!(),
                }
            })
            .collect()
    }
    #[test]
    fn detects_440hz_as_a() {
        let sample_rate = 48_000;
        let samples: Vec<_> = (0..FFT_SIZE)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / sample_rate as f32).sin() * 0.8)
            .collect();
        let mut analyzer = Analyzer::new(sample_rate);
        let snapshot = analyzer.push(&samples, 0.00001).unwrap();
        assert!(snapshot.frequency_level(440.0) > 0.5);
        assert_eq!(
            snapshot
                .chroma
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0,
            9
        );
    }
    #[test]
    fn downmixes_stereo() {
        assert_eq!(
            downmix_interleaved(&[1.0, -1.0, 0.5, 0.5], 2),
            vec![0.0, 0.5]
        );
    }

    #[test]
    fn applies_input_gain_without_clipping_analysis_samples() {
        let mut samples = [0.1, -0.25, 0.5];
        apply_input_gain(&mut samples, 4.0);
        assert_eq!(samples, [0.4, -1.0, 2.0]);
    }

    #[test]
    fn accumulates_small_wasapi_chunks_until_fft_is_ready() {
        let sample_rate = 48_000;
        let samples: Vec<_> = (0..FFT_SIZE)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / sample_rate as f32).sin() * 0.25)
            .collect();
        let mut analyzer = Analyzer::new(sample_rate);
        let mut snapshot = None;
        for chunk in samples.chunks(480) {
            snapshot = analyzer.push(chunk, 0.00001).or(snapshot);
        }
        let snapshot = snapshot.expect("4096 Samples müssen eine FFT erzeugen");
        assert!(snapshot.level > 0.1);
        assert!(snapshot.frequency_level(440.0) > 0.1);
    }

    #[test]
    fn bounds_input_buffer_for_large_wasapi_packets() {
        let mut analyzer = Analyzer::new(192_000);
        let packet = vec![0.1; 1_920];
        for _ in 0..100 {
            analyzer.push(&packet, 0.1);
            assert!(analyzer.buffer.len() < FFT_SIZE);
        }
    }

    #[test]
    fn normalized_onset_detects_note_at_threshold_point_one() {
        let sample_rate = 48_000;
        let silence = vec![0.0; FFT_SIZE];
        let tone: Vec<_> = (0..FFT_SIZE)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / sample_rate as f32).sin() * 0.4)
            .collect();
        let mut analyzer = Analyzer::new(sample_rate);
        analyzer.push(&silence, 0.1).unwrap();
        let onset = analyzer.push(&tone, 0.1).unwrap();
        assert!(onset.onset_strength >= 0.1);
        assert!(onset.notes.contains(&9));
    }

    #[test]
    fn percussion_detector_separates_bass_and_snare() {
        let bass_detector = silence_then_hit(48_000, &bass_pulse(48_000), &[113, 480, 257]);
        assert!(bass_detector.state.bass_event_id > 0);
        assert!(bass_detector.state.bass_strength >= 0.2);
        assert_eq!(bass_detector.state.drum_event_id, 0);

        let snare_detector = silence_then_hit(48_000, &snare(48_000), &[480, 71, 333]);
        assert!(snare_detector.state.drum_event_id > 0);
        assert!(snare_detector.state.drum_strength >= 0.2);
        assert_eq!(snare_detector.state.bass_event_id, 0);
    }

    #[test]
    fn percussion_detector_handles_common_sample_rates_and_packet_boundaries() {
        for sample_rate in [44_100, 48_000, 96_000] {
            let detector =
                silence_then_hit(sample_rate, &bass_pulse(sample_rate), &[37, 511, 128, 997]);
            assert!(
                detector.state.bass_event_id > 0,
                "bass transient missing at {sample_rate} Hz"
            );
        }
    }

    #[test]
    fn bass_event_is_emitted_within_thirty_milliseconds() {
        for sample_rate in [44_100, 48_000, 96_000] {
            let mut detector = PercussionDetector::new(sample_rate);
            assert!(
                detector.bass.frame_size as f32 / sample_rate as f32 <= 0.024,
                "analysis frame exceeded 24 ms at {sample_rate} Hz"
            );
            detector.push(&vec![0.0; sample_rate as usize / 10]);
            let hit = bass_pulse(sample_rate);
            let mut consumed = 0;
            for chunk in hit.chunks((sample_rate as usize / 200).max(1)) {
                detector.push(chunk);
                consumed += chunk.len();
                if detector.state.bass_event_id > 0 {
                    break;
                }
            }
            assert!(detector.state.bass_event_id > 0);
            assert!(
                consumed as f32 / sample_rate as f32 <= 0.03,
                "bass latency exceeded 30 ms at {sample_rate} Hz"
            );
        }
    }

    #[test]
    fn adaptive_detector_recovers_a_quiet_bass_transient() {
        let quiet: Vec<_> = bass_pulse(48_000)
            .into_iter()
            .map(|sample| sample * 0.18)
            .collect();
        let detector = silence_then_hit(48_000, &quiet, &[480]);
        assert!(detector.state.bass_event_id > 0);
    }

    #[test]
    fn singing_does_not_look_like_drums() {
        let detector = silence_then_hit(48_000, &vocal(48_000, 1.3), &[480, 173, 311]);
        assert_eq!(detector.state.bass_event_id, 0);
        assert_eq!(detector.state.drum_event_id, 0);
        assert!(detector.state.drum_confidence < 0.2);
    }

    #[test]
    fn high_violin_with_bow_changes_does_not_look_like_drums() {
        let detector = silence_then_hit(48_000, &violin(48_000, 1.5), &[211, 480, 97]);
        assert_eq!(detector.state.bass_event_id, 0);
        assert_eq!(detector.state.drum_event_id, 0);
        assert!(detector.state.drum_confidence < 0.2);
    }

    #[test]
    fn hard_piano_attacks_settle_as_harmonic_not_drums() {
        let detector = silence_then_hit(48_000, &piano(48_000, 1.4), &[480, 127, 349]);
        assert_eq!(detector.state.drum_event_id, 0);
        assert!(detector.state.drum_confidence < 0.2);
    }

    #[test]
    fn low_piano_bell_and_cello_do_not_trigger_bass() {
        let mut failures = Vec::new();
        for instrument in ["piano", "bell", "cello"] {
            let audio = low_pitched_instrument(48_000, instrument);
            let detector = silence_then_hit(48_000, &audio, &[137, 480, 251, 64]);
            if detector.state.bass_event_id != 0 {
                failures.push(format!(
                    "{instrument}: {} events",
                    detector.state.bass_event_id
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join(", "));
    }

    #[test]
    fn bass_and_snare_are_detected_over_singing() {
        let sample_rate = 48_000;
        let mut detector = PercussionDetector::new(sample_rate);
        detector.push(&vec![0.0; PERCUSSION_FFT_SIZE * 2]);
        let backing = vocal(sample_rate, 1.0);
        detector.push(&backing[..sample_rate as usize / 2]);
        let bass_before = detector.state.bass_event_id;
        let drum_before = detector.state.drum_event_id;
        let mut mix = backing[sample_rate as usize / 2..].to_vec();
        for (output, hit) in mix.iter_mut().zip(bass_pulse(sample_rate)) {
            *output += hit;
        }
        let snare_offset = sample_rate as usize / 4;
        for (output, hit) in mix[snare_offset..].iter_mut().zip(snare(sample_rate)) {
            *output += hit;
        }
        for chunk in mix.chunks(317) {
            detector.push(chunk);
        }
        assert!(detector.state.bass_event_id > bass_before);
        assert!(detector.state.drum_event_id > drum_before);
    }

    #[test]
    fn fast_onset_event_arrives_within_five_milliseconds() {
        let sample_rate = 48_000;
        let mut detector = FastOnsetDetector::new(sample_rate);
        detector.process(&vec![0.0; sample_rate as usize / 10], sample_rate, 0.10);

        let hit: Vec<f32> = (0..1024)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                (std::f32::consts::TAU * 900.0 * t).sin() * (-t * 80.0).exp() * 0.7
            })
            .collect();

        let mut consumed = 0usize;
        let mut seen = false;
        for chunk in hit.chunks(32) {
            consumed += chunk.len();
            if detector.process(chunk, sample_rate, 0.10).is_some() {
                seen = true;
                break;
            }
        }

        assert!(seen);
        assert!(consumed as f32 / sample_rate as f32 <= 0.005);
    }

    #[test]
    fn confirmed_superflux_bass_event_arrives_within_sixteen_milliseconds() {
        let sample_rate = 48_000;
        let mut detector = PercussionDetector::new(sample_rate);
        detector.push(&vec![0.0; sample_rate as usize / 10]);

        let before = detector.state.bass_event_id;
        let hit = bass_pulse(sample_rate);
        let mut consumed = 0usize;
        for chunk in hit.chunks(64) {
            detector.push(chunk);
            consumed += chunk.len();
            if detector.state.bass_event_id != before {
                break;
            }
        }

        assert!(detector.state.bass_event_id != before);
        assert!(
            consumed as f32 / sample_rate as f32 <= 0.016,
            "confirmed bass latency was {:.1} ms",
            consumed as f32 / sample_rate as f32 * 1_000.0
        );
    }

    fn periodic_beat_tracker_at_rate(
        sample_rate: u32,
        bpm: f32,
        subdivision: u8,
        seconds: f32,
    ) -> BeatTracker {
        let hop_size = 256;
        let mut tracker = BeatTracker::new(sample_rate, hop_size);
        let hop_seconds = hop_size as f32 / sample_rate as f32;
        let interval_frames = 60.0 / bpm / subdivision as f32 / hop_seconds;
        let total_frames = (seconds / hop_seconds) as usize;
        let mut next_onset = 0.45 / hop_seconds;
        let mut onset_index = 0usize;
        for frame in 0..total_frames {
            let hit = frame as f32 + 0.5 >= next_onset;
            let downbeat = hit && onset_index.is_multiple_of(subdivision as usize);
            if hit {
                next_onset += interval_frames;
                onset_index += 1;
            }
            let onset = if downbeat {
                1.0
            } else if hit {
                0.58
            } else {
                0.0
            };
            tracker.process(
                onset,
                if downbeat {
                    0.42
                } else if hit {
                    0.24
                } else {
                    0.012
                },
            );
        }
        tracker
    }

    fn periodic_beat_tracker(bpm: f32, subdivision: u8, seconds: f32) -> BeatTracker {
        periodic_beat_tracker_at_rate(48_000, bpm, subdivision, seconds)
    }

    #[test]
    fn beat_tracker_locks_to_fast_hardcore_tempo() {
        let tracker = periodic_beat_tracker(180.0, 1, 8.0);
        assert!((tracker.bpm - 180.0).abs() <= 4.0, "bpm={}", tracker.bpm);
        assert!(tracker.confidence >= 0.45);
        assert!(tracker.event_id >= 12);
        assert_eq!(tracker.auto_division, 1);
    }

    #[test]
    fn beat_tracker_auto_selects_sixteenth_grid_for_dense_onsets() {
        let tracker = periodic_beat_tracker(180.0, 4, 8.0);
        assert!((tracker.bpm - 180.0).abs() <= 4.0, "bpm={}", tracker.bpm);
        assert!(tracker.confidence >= 0.45);
        assert_eq!(tracker.auto_division, 4);
    }

    #[test]
    fn beat_tracker_supports_common_audio_sample_rates() {
        for sample_rate in [44_100, 48_000, 96_000] {
            let tracker = periodic_beat_tracker_at_rate(sample_rate, 174.0, 1, 8.0);
            assert!(
                (tracker.bpm - 174.0).abs() <= 4.0,
                "sample_rate={sample_rate}, bpm={}",
                tracker.bpm
            );
            assert!(tracker.confidence >= 0.4);
        }
    }

    #[test]
    fn beat_tracker_does_not_invent_a_tempo_in_silence() {
        let mut tracker = BeatTracker::new(48_000, 256);
        for _ in 0..1_500 {
            tracker.process(0.0, 0.0);
        }
        assert!(!tracker.locked);
        assert_eq!(tracker.event_id, 0);
        assert_eq!(tracker.confidence, 0.0);
    }

    #[test]
    fn sustained_bass_does_not_retrigger_continuously() {
        let sample_rate = 48_000;
        let bass: Vec<_> = (0..sample_rate as usize)
            .map(|i| (std::f32::consts::TAU * 82.0 * i as f32 / sample_rate as f32).sin() * 0.45)
            .collect();
        let detector = silence_then_hit(sample_rate, &bass, &[480]);
        assert!(
            detector.state.bass_event_id <= 2,
            "sustained bass emitted {} events",
            detector.state.bass_event_id
        );
        assert_eq!(detector.state.drum_event_id, 0);
    }
}
#[test]
fn violin_tracking_finds_held_notes_under_stronger_overtones_and_bass() {
    use std::f32::consts::TAU;

    for sample_rate in [44_100, 48_000, 96_000, 192_000] {
        let mut analyzer = Analyzer::new(sample_rate);
        analyzer.set_violin_tracking(true);
        for (note, hz) in [(55, 196.0), (69, 440.0), (81, 880.0), (93, 1760.0)] {
            let mut phase = 0.0;
            let samples: Vec<_> = (0..sample_rate / 3)
                .map(|index| {
                    let time = index as f32 / sample_rate as f32;
                    let vibrato = 2.0_f32.powf((TAU * 5.8 * time).sin() * 0.4 / 12.0);
                    phase += TAU * hz * vibrato / sample_rate as f32;
                    0.025 * phase.sin()
                        + 0.17 * (phase * 2.0).sin()
                        + 0.09 * (phase * 3.0).sin()
                        + 0.10 * (TAU * 73.0 * time).sin()
                })
                .collect();
            for (index, packet) in samples.chunks(509).enumerate() {
                if let Some(snapshot) = analyzer.push(packet, 0.25)
                    && index * 509 >= sample_rate as usize / 7
                {
                    assert_eq!(snapshot.violin_note, Some(note), "{sample_rate} Hz");
                }
            }
        }
        let silence = vec![0.0; sample_rate as usize / 4];
        assert_eq!(analyzer.push(&silence, 0.25).unwrap().violin_note, None);
    }
}
