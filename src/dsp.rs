use crate::colorchord::{ChromaticAnalyzer, dominant_notes};
use rustfft::{FftPlanner, num_complex::Complex};
use serde::Serialize;
use std::sync::Arc;

pub const FFT_SIZE: usize = 4096;

#[derive(Debug, Clone, Default, Serialize)]
pub struct AudioSnapshot {
    pub level: f32,
    pub onset_strength: f32,
    pub sample_rate: u32,
    pub spectrum: Vec<f32>,
    pub chroma: [f32; 12],
    pub notes: Vec<u8>,
    pub colorchord_chroma: [f32; 12],
    pub colorchord_notes: Vec<u8>,
    pub event_id: u64,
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
    onset_cooldown: u8,
    pending_notes: bool,
    colorchord: ChromaticAnalyzer,
    event_id: u64,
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
            onset_cooldown: 0,
            pending_notes: false,
            colorchord: ChromaticAnalyzer::default(),
            event_id: 0,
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
        self.onset_cooldown = 0;
        self.pending_notes = false;
        self.colorchord.reset();
        self.event_id = 0;
    }

    pub fn push(&mut self, mono: &[f32], onset_threshold: f32) -> Option<AudioSnapshot> {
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
        let onset_strength = if self.flux_initialized {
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
            let midi = 69.0 + 12.0 * (hz / 440.0).log2();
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
        let emit_notes = self.pending_notes;
        self.pending_notes = false;
        if self.onset_cooldown > 0 {
            self.onset_cooldown -= 1;
        }
        if onset_strength >= onset_threshold.clamp(0.05, 1.0) && self.onset_cooldown == 0 {
            self.pending_notes = true;
            self.onset_cooldown = 5;
            self.event_id = self.event_id.wrapping_add(1).max(1);
        }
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
        // Keep only the samples required for the next 75%-overlapped window.
        // WASAPI packets may be larger than one FFT hop; draining one fixed
        // hop would then leave samples behind and grow this buffer forever.
        let retained = FFT_SIZE - FFT_SIZE / 4;
        let drain = self.buffer.len().saturating_sub(retained);
        self.buffer.drain(..drain);
        Some(AudioSnapshot {
            level,
            onset_strength,
            sample_rate: self.sample_rate,
            spectrum,
            chroma,
            notes,
            colorchord_chroma,
            colorchord_notes,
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
        let pitched = analyzer.push(&tone[..FFT_SIZE / 4], 0.1).unwrap();
        assert!(pitched.notes.contains(&9));
    }
}
