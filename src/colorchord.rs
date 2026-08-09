//! Independent chromatic analyzer inspired by ColorChord's published theory.
//! https://github.com/cnlohr/colorchord/blob/master/docs/TheoryOfCCDFT.md
//! It evaluates logarithmically spaced musical pitches directly with Goertzel
//! filters, folds equal pitches from several octaves together and smooths the
//! resulting chroma.

const FINE_BINS: usize = 36;
const BINS_PER_SEMITONE: f32 = 3.0;
const HIGHEST_HZ: f32 = 4_200.0;

pub struct ChromaticAnalyzer {
    smoothed: [f32; FINE_BINS],
    initialized: bool,
}

impl Default for ChromaticAnalyzer {
    fn default() -> Self {
        Self {
            smoothed: [0.0; FINE_BINS],
            initialized: false,
        }
    }
}

impl ChromaticAnalyzer {
    pub fn reset(&mut self) {
        self.smoothed.fill(0.0);
        self.initialized = false;
    }

    pub fn analyze(&mut self, samples: &[f32], sample_rate: u32) -> [f32; 12] {
        if samples.is_empty() || sample_rate == 0 {
            return [0.0; 12];
        }
        let mut folded = [0.0f32; FINE_BINS];
        let ratio = 2.0f32.powf(1.0 / FINE_BINS as f32);
        let mut frequency = 55.0f32;
        let mut fine_bin = 9 * BINS_PER_SEMITONE as usize;
        while frequency <= HIGHEST_HZ.min(sample_rate as f32 * 0.45) {
            let magnitude = goertzel(samples, sample_rate, frequency);
            folded[fine_bin % FINE_BINS] += magnitude / (frequency / 55.0).sqrt();
            fine_bin += 1;
            frequency *= ratio;
        }

        let mut ordered = folded;
        ordered.sort_by(f32::total_cmp);
        let floor = ordered[FINE_BINS / 4];
        for (index, target) in folded.into_iter().enumerate() {
            let target = (target - floor * 0.85).max(0.0);
            let coefficient = if !self.initialized || target > self.smoothed[index] {
                0.48
            } else {
                0.12
            };
            self.smoothed[index] += (target - self.smoothed[index]) * coefficient;
        }
        self.initialized = true;

        let mut chroma = [0.0f32; 12];
        for (fine_bin, magnitude) in self.smoothed.iter().copied().enumerate() {
            let note_position = fine_bin as f32 / BINS_PER_SEMITONE;
            let lower = note_position.floor() as usize;
            let fraction = note_position.fract();
            chroma[lower] += magnitude * (1.0 - fraction);
            chroma[(lower + 1) % 12] += magnitude * fraction;
        }
        let maximum = chroma.iter().copied().fold(0.0, f32::max);
        if maximum > 1.0e-7 {
            for value in &mut chroma {
                *value = (*value / maximum).clamp(0.0, 1.0);
            }
        }
        chroma
    }
}

fn goertzel(samples: &[f32], sample_rate: u32, frequency: f32) -> f32 {
    let coefficient = 2.0 * (std::f32::consts::TAU * frequency / sample_rate as f32).cos();
    let mut previous = 0.0f32;
    let mut previous_two = 0.0f32;
    for &sample in samples {
        let current = sample + coefficient * previous - previous_two;
        previous_two = previous;
        previous = current;
    }
    let power =
        previous * previous + previous_two * previous_two - coefficient * previous * previous_two;
    (power.max(0.0).sqrt() * 2.0 / samples.len() as f32).clamp(0.0, 1.0)
}

pub fn dominant_notes(chroma: &[f32; 12], relative_threshold: f32, limit: usize) -> Vec<u8> {
    let maximum = chroma.iter().copied().fold(0.0, f32::max);
    if maximum <= 1.0e-6 {
        return vec![];
    }
    let threshold = maximum * relative_threshold.clamp(0.05, 1.0);
    let mut peaks: Vec<_> = (0..12)
        .filter(|&note| {
            chroma[note] >= threshold
                && chroma[note] >= chroma[(note + 11) % 12]
                && chroma[note] >= chroma[(note + 1) % 12]
        })
        .map(|note| (note as u8, chroma[note]))
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    peaks.truncate(limit);
    peaks.into_iter().map(|(note, _)| note).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones(frequencies: &[f32]) -> Vec<f32> {
        (0..4096)
            .map(|index| {
                frequencies
                    .iter()
                    .map(|frequency| {
                        (std::f32::consts::TAU * frequency * index as f32 / 48_000.0).sin()
                            / frequencies.len() as f32
                    })
                    .sum()
            })
            .collect()
    }

    #[test]
    fn folds_the_same_note_from_different_octaves() {
        for frequency in [220.0, 440.0, 880.0] {
            let chroma = ChromaticAnalyzer::default().analyze(&tones(&[frequency]), 48_000);
            assert_eq!(dominant_notes(&chroma, 0.35, 1), vec![9]);
        }
    }

    #[test]
    fn keeps_multiple_chord_notes() {
        let mut analyzer = ChromaticAnalyzer::default();
        let chroma = analyzer.analyze(&tones(&[261.63, 329.63, 392.0]), 48_000);
        let notes = dominant_notes(&chroma, 0.22, 4);
        assert!(notes.contains(&0));
        assert!(notes.contains(&4));
        assert!(notes.contains(&7));
    }
}
