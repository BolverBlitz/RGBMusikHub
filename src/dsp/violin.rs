use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::{collections::VecDeque, f32::consts::TAU, sync::Arc};

const MIN_HZ: f32 = 180.0;
const MAX_HZ: f32 = 4_000.0;

pub(super) struct ViolinTracker {
    sample_rate: f32,
    decimation: u32,
    phase: u32,
    bass_alpha: f32,
    treble_alpha: f32,
    bass: [f32; 2],
    filtered: [f32; 2],
    samples: VecDeque<f32>,
    difference: Vec<f32>,
    spectrum: HarmonicSpectrum,
    window_size: usize,
    hop_size: usize,
    since_analysis: usize,
    note: Option<u8>,
    pending: Option<(u8, u8)>,
    missed_frames: u8,
}

impl ViolinTracker {
    pub(super) fn new(input_rate: u32) -> Self {
        let decimation = input_rate.div_ceil(24_000).max(1);
        let sample_rate = input_rate as f32 / decimation as f32;
        let window_size = (sample_rate * 0.036) as usize;
        let max_lag = (sample_rate / MIN_HZ).ceil() as usize;
        let coefficient = |hz: f32| 1.0 - (-TAU * hz / input_rate.max(1) as f32).exp();
        Self {
            sample_rate,
            decimation,
            phase: 0,
            bass_alpha: coefficient(160.0),
            treble_alpha: coefficient(4_600.0_f32.min(sample_rate * 0.25)),
            bass: [0.0; 2],
            filtered: [0.0; 2],
            samples: VecDeque::with_capacity(window_size + max_lag + 1),
            difference: vec![1.0; max_lag + 2],
            spectrum: HarmonicSpectrum::new(window_size + max_lag + 1),
            window_size,
            hop_size: (sample_rate * 0.016).round().max(1.0) as usize,
            since_analysis: 0,
            note: None,
            pending: None,
            missed_frames: 0,
        }
    }

    pub(super) fn push(&mut self, input: &[f32]) -> Option<u8> {
        let needed = self.window_size + self.difference.len() - 1;
        for &sample in input {
            let mut value = sample;
            // Roll off bass accompaniment and smooth before downsampling.
            for (bass, low_pass) in self.bass.iter_mut().zip(&mut self.filtered) {
                *bass += (value - *bass) * self.bass_alpha;
                value -= *bass;
                *low_pass += (value - *low_pass) * self.treble_alpha;
                value = *low_pass;
            }
            self.phase += 1;
            if self.phase < self.decimation {
                continue;
            }
            self.phase = 0;
            if self.samples.len() == needed {
                self.samples.pop_front();
            }
            self.samples.push_back(value);
            self.since_analysis += 1;
            if self.samples.len() == needed && self.since_analysis >= self.hop_size {
                self.since_analysis = 0;
                let pitch = self.estimate_pitch();
                self.update_note(pitch);
            }
        }
        self.note
    }

    fn estimate_pitch(&mut self) -> Option<f32> {
        let samples = self.samples.make_contiguous();
        let energy: f32 = samples.iter().map(|sample| sample * sample).sum();
        if energy < 0.000_001 * samples.len() as f32 {
            return None;
        }

        let periodic = periodic_pitch(
            samples,
            self.window_size,
            self.sample_rate,
            &mut self.difference,
        );
        if let Some((hz, error)) = periodic
            && error < 0.16
        {
            return Some(super::pitch_midi(hz));
        }
        self.spectrum
            .estimate(samples, self.sample_rate, self.note)
            .or_else(|| periodic.map(|(hz, _)| super::pitch_midi(hz)))
    }

    fn update_note(&mut self, pitch: Option<f32>) {
        let Some(pitch) = pitch else {
            self.pending = None;
            self.missed_frames = self.missed_frames.saturating_add(1);
            if self.missed_frames >= 6 {
                self.note = None;
            }
            return;
        };
        self.missed_frames = 0;
        // Hysteresis and consecutive estimates suppress flicker from vibrato,
        // bow changes and brief octave jumps to a prominent overtone.
        if self
            .note
            .is_some_and(|note| (pitch - f32::from(note)).abs() < 0.68)
        {
            self.pending = None;
            return;
        }
        let note = pitch.round() as u8;
        let confirmations = self
            .pending
            .filter(|&(pending, _)| pending == note)
            .map_or(1, |(_, frames)| frames + 1);
        let needed = match self.note.map(|previous| previous.abs_diff(note)) {
            None => 2,
            Some(12 | 24 | 36) => 5,
            _ => 3,
        };
        if confirmations >= needed {
            self.note = Some(note);
            self.pending = None;
        } else {
            self.pending = Some((note, confirmations));
        }
    }
}

fn periodic_pitch(
    samples: &[f32],
    window_size: usize,
    sample_rate: f32,
    difference: &mut [f32],
) -> Option<(f32, f32)> {
    // YIN: compare the waveform with delayed copies and normalize the
    // squared differences by their cumulative mean. Harmonics share the
    // fundamental's period even when the strongest peak is an overtone.
    let reference = &samples[..window_size];
    let mut sum = 0.0;
    for (lag, normalized) in difference.iter_mut().enumerate().skip(1) {
        let shifted = &samples[lag..lag + window_size];
        let distance: f32 = reference
            .iter()
            .zip(shifted)
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        sum += distance;
        *normalized = if sum > 0.0 {
            distance * lag as f32 / sum
        } else {
            1.0
        };
    }
    let first = ((sample_rate / MAX_HZ).floor() as usize).max(1);
    let last = difference.len() - 2;
    let dips = (first..=last).filter(|&lag| {
        difference[lag] < 0.34
            && difference[lag] <= difference[lag - 1]
            && difference[lag] < difference[lag + 1]
    });
    let lag = dips.clone().next()?;
    let refined = |lag: usize| {
        let (fraction, value) =
            refine_peak(difference[lag - 1], difference[lag], difference[lag + 1]);
        (lag as f32 + fraction, value)
    };
    let (period, error) = refined(lag);
    // A much cleaner dip at a multiple can recover a weak fundamental
    // when the first dip is caused by a particularly strong overtone.
    let (period, error) = dips
        .skip(1)
        .map(refined)
        .find(|&(longer, lower_error)| {
            let multiple = (longer / period).round();
            multiple >= 2.0
                && (longer / multiple - period).abs() <= 0.8
                && lower_error + 0.12 < error
        })
        .unwrap_or((period, error));
    let hz = sample_rate / period;
    (MIN_HZ..=MAX_HZ).contains(&hz).then_some((hz, error))
}

fn refine_peak(left: f32, middle: f32, right: f32) -> (f32, f32) {
    let curvature = left - 2.0 * middle + right;
    let shift = if curvature.abs() > f32::EPSILON {
        (0.5 * (left - right) / curvature).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    (shift, middle - 0.5 * curvature * shift * shift)
}

struct HarmonicSpectrum {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    bins: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    magnitudes: Vec<f32>,
    peaks: Vec<(f32, f32)>,
}

impl HarmonicSpectrum {
    fn new(frame_size: usize) -> Self {
        let size = (frame_size * 2).next_power_of_two();
        let fft = FftPlanner::new().plan_fft_forward(size);
        let scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
        Self {
            fft,
            window: (0..frame_size)
                .map(|index| 0.5 - 0.5 * (TAU * index as f32 / frame_size as f32).cos())
                .collect(),
            bins: vec![Complex::default(); size],
            scratch,
            magnitudes: vec![0.0; size / 2],
            peaks: Vec::new(),
        }
    }

    fn estimate(&mut self, samples: &[f32], sample_rate: f32, previous: Option<u8>) -> Option<f32> {
        let (frame, padding) = self.bins.split_at_mut(samples.len());
        for ((bin, &sample), &weight) in frame.iter_mut().zip(samples).zip(&self.window) {
            *bin = Complex::new(sample * weight, 0.0);
        }
        padding.fill(Complex::default());
        self.fft
            .process_with_scratch(&mut self.bins, &mut self.scratch);
        for (magnitude, bin) in self.magnitudes.iter_mut().zip(&self.bins) {
            *magnitude = bin.norm();
        }
        let hz_per_bin = sample_rate / self.bins.len() as f32;
        let first = (MIN_HZ / hz_per_bin).floor() as usize;
        let last = ((8_000.0 / hz_per_bin) as usize).min(self.magnitudes.len() - 2);
        let strongest = self
            .magnitudes
            .get(first..=last)?
            .iter()
            .copied()
            .fold(0.0, f32::max);
        self.peaks.clear();
        for index in first.max(1)..=last {
            let [left, middle, right] = [
                self.magnitudes[index - 1],
                self.magnitudes[index],
                self.magnitudes[index + 1],
            ];
            if middle > strongest * 0.07 && middle > left && middle >= right {
                let (shift, strength) = refine_peak(left, middle, right);
                self.peaks
                    .push(((index as f32 + shift) * hz_per_bin, strength / strongest));
            }
        }

        // In a mix, look for a family of spectral peaks at integer multiples.
        // Requiring adjacent partials distinguishes a likely fundamental
        // from arbitrary weak subharmonics of a loud peak.
        self.peaks
            .iter()
            .flat_map(|&(peak, _)| (1..=4).map(move |partial| peak / partial as f32))
            .filter(|hz| (MIN_HZ..=MAX_HZ).contains(hz))
            .filter_map(|hz| {
                let partials = [1.0, 2.0, 3.0, 4.0, 5.0].map(|harmonic| {
                    let target = hz * harmonic;
                    let tolerance = (target * 0.014).max(11.0);
                    let start = self
                        .peaks
                        .partition_point(|&(frequency, _)| frequency < target - tolerance);
                    self.peaks[start..]
                        .iter()
                        .take_while(|&&(frequency, _)| frequency <= target + tolerance)
                        .map(|&(frequency, strength)| {
                            strength * (1.0 - 0.5 * (frequency - target).abs() / tolerance)
                        })
                        .fold(0.0, f32::max)
                });
                let [first, second, third, fourth, fifth] = partials;
                let score = first + 0.85 * second + 0.75 * third + 0.55 * fourth + 0.45 * fifth;
                let supported = (first > 0.09 && (second > 0.11 || third > 0.11))
                    || (second > 0.19 && third > 0.19);
                if !supported || score < 0.48 {
                    return None;
                }
                let midi = super::pitch_midi(hz);
                let continuity =
                    if previous.is_some_and(|note| (midi - f32::from(note)).abs() < 0.7) {
                        1.08
                    } else {
                        1.0
                    };
                Some((midi, score * continuity))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(midi, _)| midi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_harmonic_melody_over_unrelated_tones() {
        let rate = 48_000;
        let mut tracker = ViolinTracker::new(rate);
        for frame in 0..25 {
            let samples: Vec<_> = (0..768)
                .map(|index| {
                    let time = (frame * 768 + index) as f32 / rate as f32;
                    let melody = TAU * 659.255 * time;
                    0.07 * melody.sin()
                        + 0.16 * (melody * 2.0).sin()
                        + 0.13 * (melody * 3.0).sin()
                        + 0.22 * (TAU * 277.18 * time).sin()
                        + 0.18 * (TAU * 369.99 * time).sin()
                })
                .collect();
            let note = tracker.push(&samples);
            if frame >= 6 {
                assert_eq!(note, Some(76), "frame {frame}");
            }
        }
    }
}
