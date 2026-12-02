use crate::{
    colorchord::dominant_notes,
    dsp::{AudioSnapshot, pitch_midi},
    model::*,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Rgbw {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub w: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControllerFrame {
    pub controller_id: Uuid,
    pub pixels: Vec<Rgbw>,
}

#[derive(Default)]
struct GroupState {
    smoothed: f32,
    pulse: f32,
    particles: Vec<Particle>,
    last_note_event: u64,
    last_bass_event: u64,
    last_drum_event: u64,
    last_beat_event: u64,
    violin_motion: ViolinMotionState,
}

#[derive(Default)]
struct ViolinMotionState {
    last_note: Option<u8>,
    silence: f32,
    offset: f32,
    target: f32,
    intensity: f32,
}

impl ViolinMotionState {
    fn advance(&mut self, note: Option<u8>, intensity: f32, common: &CommonEffect, dt: f32) {
        self.target *= (-dt / 0.75).exp();
        if let Some(note) = note {
            self.silence = 0.0;
            if let Some(previous) = self.last_note {
                let interval = f32::from(note) - f32::from(previous);
                if interval != 0.0 {
                    let push = (0.16 + 0.045 * (interval.abs() - 1.0)).min(0.5);
                    let previous_target = (self.target * interval.signum()).max(0.0);
                    self.target = (previous_target + push).min(0.5) * interval.signum();
                }
            } else {
                self.offset = 0.0;
                self.target = 0.0;
            }
            self.last_note = Some(note);
        } else {
            self.silence += dt;
            if self.silence >= 0.25 {
                self.last_note = None;
            }
        }
        self.offset += (self.target - self.offset) * (1.0 - (-dt / 0.045).exp());
        let response = if intensity > self.intensity {
            common.attack
        } else {
            common.release
        };
        self.intensity += (intensity - self.intensity) * (1.0 - (1.0 - response).powf(dt * 30.0));
    }
}
struct Particle {
    position: f32,
    direction: f32,
    note: Option<u8>,
    intensity: f32,
    age: f32,
}

#[derive(Default)]
pub struct Renderer {
    states: HashMap<Uuid, GroupState>,
    violin_preset: Option<Uuid>,
}

impl Renderer {
    pub fn render(
        &mut self,
        config: &AppConfig,
        snapshot: &AudioSnapshot,
        dt: f32,
    ) -> Vec<ControllerFrame> {
        let (Some(layout_id), Some(preset_id)) = (config.active_layout_id, config.active_preset_id)
        else {
            return vec![];
        };
        if self.violin_preset != config.active_preset_id {
            self.violin_preset = config.active_preset_id;
            for state in self.states.values_mut() {
                state.violin_motion = ViolinMotionState::default();
            }
        }
        let Some(layout) = config.layouts.iter().find(|l| l.id == layout_id) else {
            return vec![];
        };
        let Some(preset) = config
            .presets
            .iter()
            .find(|p| p.id == preset_id && p.layout_id == layout.id)
        else {
            return vec![];
        };
        let mut frames: HashMap<Uuid, Vec<Rgbw>> = config
            .controllers
            .iter()
            .map(|c| (c.id, vec![Rgbw::default(); c.led_count as usize]))
            .collect();
        let strip_map: HashMap<_, _> = layout.strips.iter().map(|s| (s.id, s)).collect();
        for assignment in &preset.effects {
            let Some(group) = layout.groups.iter().find(|g| g.id == assignment.group_id) else {
                continue;
            };
            let mapping = group_mapping(group, &strip_map);
            let colors = self.render_effect(
                group.id,
                &assignment.effect,
                mapping.len(),
                snapshot,
                dt,
                preset.master_brightness,
            );
            for ((controller_id, index), color) in mapping.into_iter().zip(colors) {
                if let Some(frame) = frames.get_mut(&controller_id)
                    && let Some(pixel) = frame.get_mut(index as usize)
                {
                    *pixel = color;
                }
            }
        }
        frames
            .into_iter()
            .map(|(controller_id, pixels)| ControllerFrame {
                controller_id,
                pixels,
            })
            .collect()
    }

    fn render_effect(
        &mut self,
        group_id: Uuid,
        effect: &Effect,
        len: usize,
        snapshot: &AudioSnapshot,
        dt: f32,
        master: f32,
    ) -> Vec<Rgbw> {
        if len == 0 {
            return vec![];
        }
        let common = effect.common();
        let raw = ((snapshot.band_level(common.low_hz, common.high_hz) - common.noise_gate)
            .max(0.0)
            * common.sensitivity
            * 5.0)
            .clamp(0.0, 1.0);
        let state = self.states.entry(group_id).or_default();
        if !matches!(effect, Effect::ViolinMotion { .. }) {
            state.violin_motion = ViolinMotionState::default();
        }
        let smoothing = if raw > state.smoothed {
            common.attack
        } else {
            common.release
        };
        state.smoothed += (raw - state.smoothed) * smoothing.clamp(0.0, 1.0);
        match effect {
            Effect::Amplitude {
                origin,
                origin_position,
                ..
            } => (0..len)
                .map(|i| {
                    let distance = amplitude_distance(*origin, *origin_position, i, len);
                    if *origin == Origin::Full || distance <= state.smoothed {
                        color_at_position(common, distance, state.smoothed, master)
                    } else {
                        Rgbw::default()
                    }
                })
                .collect(),
            Effect::Spectrum { mapping, .. } => (0..len)
                .map(|i| {
                    let position = match mapping {
                        SpectrumMapping::Linear => (i as f32 + 0.5) / len as f32,
                        SpectrumMapping::Mirror => {
                            (((i as f32 + 0.5) / len as f32 - 0.5).abs() * 2.0).clamp(0.0, 1.0)
                        }
                    };
                    let hz = log_frequency(common.low_hz, common.high_hz, position);
                    let value = ((snapshot.frequency_level(hz) - common.noise_gate).max(0.0)
                        * common.sensitivity
                        * 4.0)
                        .clamp(0.0, 1.0);
                    color_at(common, value, master)
                })
                .collect(),
            Effect::ColorChord {
                note_colors,
                peak_threshold,
                ..
            } => {
                let mut peaks = dominant_notes(&snapshot.colorchord_chroma, *peak_threshold, 6);
                peaks.sort_unstable();
                let weights: Vec<_> = peaks
                    .iter()
                    .map(|&note| {
                        (snapshot.colorchord_chroma[note as usize] * common.sensitivity)
                            .clamp(0.0, 1.0)
                            .powf(1.35)
                    })
                    .collect();
                let total = weights.iter().sum::<f32>();
                if total <= 1.0e-6 || state.smoothed <= 1.0e-4 {
                    vec![Rgbw::default(); len]
                } else {
                    (0..len)
                        .map(|index| {
                            let target = (index as f32 + 0.5) / len as f32 * total;
                            let mut accumulated = 0.0;
                            let mut selected = peaks[peaks.len() - 1];
                            for (&note, &weight) in peaks.iter().zip(&weights) {
                                accumulated += weight;
                                if target <= accumulated {
                                    selected = note;
                                    break;
                                }
                            }
                            let intensity =
                                snapshot.colorchord_chroma[selected as usize] * state.smoothed;
                            rgb_to_rgbw(
                                note_colors[selected as usize].map(|value| value as f32 / 255.0),
                                common,
                                master * intensity,
                            )
                        })
                        .collect()
                }
            }
            Effect::NoteSegments {
                note_colors,
                note_sections,
                color_mode,
                peak_threshold,
                ..
            } => {
                let peaks = dominant_notes(&snapshot.colorchord_chroma, *peak_threshold, 12);
                if peaks.is_empty() || state.smoothed <= 1.0e-4 {
                    vec![Rgbw::default(); len]
                } else {
                    (0..len)
                        .map(|index| {
                            let position = (index as f32 + 0.5) / len as f32;
                            let selected = peaks
                                .iter()
                                .copied()
                                .filter(|note| {
                                    let section = note_sections[*note as usize];
                                    position >= section.start
                                        && (position < section.end
                                            || section.end >= 1.0 && position <= 1.0)
                                })
                                .max_by(|left, right| {
                                    snapshot.colorchord_chroma[*left as usize]
                                        .total_cmp(&snapshot.colorchord_chroma[*right as usize])
                                });
                            let Some(note) = selected else {
                                return Rgbw::default();
                            };
                            let intensity = (snapshot.colorchord_chroma[note as usize]
                                * common.sensitivity
                                * state.smoothed)
                                .clamp(0.0, 1.0);
                            match color_mode {
                                NoteColorMode::ColorWheel => rgb_to_rgbw(
                                    note_wheel_rgb(note as usize),
                                    common,
                                    master * intensity,
                                ),
                                NoteColorMode::Custom => rgb_to_rgbw(
                                    note_colors[note as usize].map(|value| value as f32 / 255.0),
                                    common,
                                    master * intensity,
                                ),
                                NoteColorMode::White => Rgbw {
                                    w: (255.0 * common.brightness * master * intensity)
                                        .clamp(0.0, 255.0)
                                        .round() as u8,
                                    ..Rgbw::default()
                                },
                            }
                        })
                        .collect()
                }
            }
            Effect::ViolinSegments { .. } => {
                let (low, high, note, intensity) = violin_signal(common, snapshot);
                let mut pixels = vec![Rgbw::default(); len];
                if let Some(note) = note {
                    let segment = usize::from(note - low);
                    let count = usize::from(high - low) + 1;
                    let position = segment as f32 / (count - 1).max(1) as f32;
                    let color = color_at_position(common, position, intensity, master);
                    if len < count {
                        // Short strips share LEDs between neighboring semitones.
                        pixels[(position * (len - 1) as f32).round() as usize] = color;
                    } else {
                        pixels[segment * len / count..(segment + 1) * len / count].fill(color);
                    }
                }
                pixels
            }
            Effect::ViolinMotion { .. } => {
                let (_, _, note, intensity) = violin_signal(common, snapshot);
                let motion = &mut state.violin_motion;
                motion.advance(note, intensity, common, dt);
                let position = 0.5 + motion.offset;
                let color = gradient(&common.gradient, position);
                let center = position * (len - 1) as f32;
                let radius = (len as f32 * 0.07).max(1.5);
                (0..len)
                    .map(|index| {
                        let glow = (1.0 - (index as f32 - center).abs() / radius).max(0.0);
                        rgb_to_rgbw(color, common, master * motion.intensity * glow)
                    })
                    .collect()
            }
            Effect::Percussion {
                target,
                color_style,
                solid_color,
                ..
            } => {
                state.pulse *= (-dt.max(0.0) / 0.16).exp();
                for strength in percussion_events(state, *target, snapshot) {
                    if strength >= percussion_threshold(common.sensitivity) {
                        state.pulse = state.pulse.max(strength);
                    }
                }
                (0..len)
                    .map(|index| {
                        let position = if len <= 1 {
                            0.5
                        } else {
                            index as f32 / (len - 1) as f32
                        };
                        let rgb = match color_style {
                            PercussionColorStyle::Solid => {
                                solid_color.map(|channel| channel as f32 / 255.0)
                            }
                            PercussionColorStyle::Gradient => gradient(&common.gradient, position),
                        };
                        rgb_to_rgbw(rgb, common, master * state.pulse)
                    })
                    .collect()
            }
            Effect::Beat {
                division,
                color_style,
                solid_color,
                pulse_decay,
                ..
            } => {
                state.pulse *= (-dt.max(0.0) / pulse_decay.max(0.03)).exp();
                if let Some(strength) = beat_event(state, *division, snapshot) {
                    let adjusted = (strength * common.sensitivity.max(0.1).sqrt()).clamp(0.0, 1.0);
                    if adjusted >= percussion_threshold(common.sensitivity) {
                        state.pulse = state.pulse.max(adjusted);
                    }
                }
                (0..len)
                    .map(|index| {
                        let position = if len <= 1 {
                            0.5
                        } else {
                            index as f32 / (len - 1) as f32
                        };
                        let rgb = match color_style {
                            PercussionColorStyle::Solid => {
                                solid_color.map(|channel| channel as f32 / 255.0)
                            }
                            PercussionColorStyle::Gradient => gradient(&common.gradient, position),
                        };
                        rgb_to_rgbw(rgb, common, master * state.pulse)
                    })
                    .collect()
            }
            Effect::NoteFlow {
                origin,
                speed,
                trail,
                analyzer,
                trigger,
                beat_division,
                color_style,
                solid_color,
                note_colors,
                ..
            } => {
                let trail = trail.max(0.005);
                for particle in &mut state.particles {
                    particle.position += particle.direction * speed.max(0.01) * dt;
                    particle.age += dt;
                }
                state
                    .particles
                    .retain(|p| (-trail..=1.0 + trail).contains(&p.position) && p.age < 8.0);

                if *trigger == FlowTrigger::Notes {
                    let notes = match analyzer {
                        NoteAnalyzer::AdaptiveFft => &snapshot.notes,
                        NoteAnalyzer::ColorChord => &snapshot.colorchord_notes,
                    };
                    if !notes.is_empty() && snapshot.event_id != state.last_note_event {
                        state.last_note_event = snapshot.event_id;
                        for &note in notes {
                            spawn_particle(state, *origin, Some(note), 1.0);
                        }
                    }
                } else if *trigger == FlowTrigger::Beat {
                    if let Some(strength) = beat_event(state, *beat_division, snapshot) {
                        let adjusted =
                            (strength * common.sensitivity.max(0.1).sqrt()).clamp(0.0, 1.0);
                        if adjusted >= percussion_threshold(common.sensitivity) {
                            spawn_particle(state, *origin, None, adjusted);
                        }
                    }
                } else {
                    let target = match trigger {
                        FlowTrigger::Bass => PercussionTarget::Bass,
                        FlowTrigger::Drums => PercussionTarget::Drums,
                        FlowTrigger::Both => PercussionTarget::Both,
                        FlowTrigger::Notes => unreachable!(),
                        FlowTrigger::Beat => unreachable!(),
                    };
                    for strength in percussion_events(state, target, snapshot) {
                        if strength >= percussion_threshold(common.sensitivity) {
                            spawn_particle(state, *origin, None, strength);
                        }
                    }
                }
                let mut out = vec![Rgbw::default(); len];
                let led_width = 1.0 / len as f32;
                for (i, pixel) in out.iter_mut().enumerate() {
                    let led_center = (i as f32 + 0.5) * led_width;
                    let pos = if len == 1 {
                        0.5
                    } else {
                        i as f32 / (len - 1) as f32
                    };
                    let mut rgb = [0.0f32; 3];
                    for particle in &state.particles {
                        let distance_behind = (particle.position - led_center) * particle.direction;
                        // Ramp up from the LED's near edge to its center as the head enters it.
                        let head = (1.0 + 2.0 * distance_behind / led_width).clamp(0.0, 1.0);
                        let tail = (1.0 - distance_behind.max(0.0) / trail).max(0.0);
                        let strength = head * tail;
                        let particle_color = particle
                            .note
                            .map(|note| {
                                note_colors[note as usize].map(|channel| channel as f32 / 255.0)
                            })
                            .unwrap_or_else(|| match color_style {
                                PercussionColorStyle::Solid => {
                                    solid_color.map(|channel| channel as f32 / 255.0)
                                }
                                PercussionColorStyle::Gradient => gradient(&common.gradient, pos),
                            });
                        for channel in 0..3 {
                            rgb[channel] = rgb[channel]
                                .max(particle_color[channel] * strength * particle.intensity);
                        }
                    }
                    *pixel = rgb_to_rgbw(rgb, common, master);
                }
                out
            }
        }
    }
}

fn violin_signal(common: &CommonEffect, snapshot: &AudioSnapshot) -> (u8, u8, Option<u8>, f32) {
    let low = pitch_midi(common.low_hz).round() as u8;
    let high = pitch_midi(common.high_hz).round() as u8;
    let intensity =
        ((snapshot.level - common.noise_gate) * common.sensitivity * 5.0).clamp(0.0, 1.0);
    let note = snapshot
        .violin_note
        .filter(|note| (low..=high).contains(note) && intensity > 0.0);
    (
        low,
        high,
        note,
        if note.is_some() { intensity } else { 0.0 },
    )
}

fn spawn_particle(state: &mut GroupState, origin: Origin, note: Option<u8>, intensity: f32) {
    match origin {
        Origin::Right => state.particles.push(Particle {
            position: 1.0,
            direction: -1.0,
            note,
            intensity,
            age: 0.0,
        }),
        Origin::Center => {
            state.particles.push(Particle {
                position: 0.5,
                direction: -1.0,
                note,
                intensity,
                age: 0.0,
            });
            state.particles.push(Particle {
                position: 0.5,
                direction: 1.0,
                note,
                intensity,
                age: 0.0,
            });
        }
        _ => state.particles.push(Particle {
            position: 0.0,
            direction: 1.0,
            note,
            intensity,
            age: 0.0,
        }),
    }
}

fn percussion_threshold(sensitivity: f32) -> f32 {
    (0.1 / sensitivity.max(0.1).sqrt()).clamp(0.04, 0.35)
}

fn percussion_events(
    state: &mut GroupState,
    target: PercussionTarget,
    snapshot: &AudioSnapshot,
) -> Vec<f32> {
    let mut strengths = Vec::with_capacity(2);
    let new_bass = snapshot.bass_event_id != 0 && snapshot.bass_event_id != state.last_bass_event;
    let new_drum = snapshot.drum_event_id != 0 && snapshot.drum_event_id != state.last_drum_event;
    if new_bass {
        state.last_bass_event = snapshot.bass_event_id;
    }
    if new_drum {
        state.last_drum_event = snapshot.drum_event_id;
    }
    if new_bass && matches!(target, PercussionTarget::Bass | PercussionTarget::Both) {
        strengths.push(snapshot.bass_strength);
    }
    if new_drum && matches!(target, PercussionTarget::Drums | PercussionTarget::Both) {
        strengths.push(snapshot.drum_strength);
    }
    strengths
}

fn beat_event(
    state: &mut GroupState,
    division: BeatDivision,
    snapshot: &AudioSnapshot,
) -> Option<f32> {
    if snapshot.beat_event_id == 0 || snapshot.beat_event_id == state.last_beat_event {
        return None;
    }
    state.last_beat_event = snapshot.beat_event_id;
    let factor = match division {
        BeatDivision::Beat => 1,
        BeatDivision::HalfBeat => 2,
        BeatDivision::QuarterBeat => 4,
        BeatDivision::Auto => snapshot.beat_auto_division.clamp(1, 4),
    };
    let selected = match factor {
        4 => true,
        2 => snapshot.beat_tick.is_multiple_of(2),
        _ => snapshot.beat_tick == 0,
    };
    selected.then_some(snapshot.beat_strength)
}

fn group_mapping(group: &LedGroup, strips: &HashMap<Uuid, &Strip>) -> Vec<(Uuid, u16)> {
    let mut result = vec![];
    let mut mapped = HashSet::new();
    for span in &group.spans {
        let Some(strip) = strips.get(&span.strip_id) else {
            continue;
        };
        let locals: Box<dyn Iterator<Item = u16>> = if span.reverse {
            Box::new((span.start..span.start + span.length).rev())
        } else {
            Box::new(span.start..span.start + span.length)
        };
        for local in locals {
            let physical = match strip.direction {
                IndexDirection::Forward => strip.start_index + local,
                IndexDirection::Reverse => strip.start_index + strip.length - 1 - local,
            };
            if mapped.insert((strip.controller_id, physical)) {
                result.push((strip.controller_id, physical));
            }
        }
    }
    result
}

fn log_frequency(low: f32, high: f32, position: f32) -> f32 {
    let low = low.max(1.0);
    let high = high.max(low + 1.0);
    low * (high / low).powf(position.clamp(0.0, 1.0))
}

fn amplitude_distance(origin: Origin, origin_position: f32, index: usize, len: usize) -> f32 {
    if len <= 1 || origin == Origin::Full {
        return if origin == Origin::Full && len > 1 {
            index as f32 / (len - 1) as f32
        } else {
            0.0
        };
    }
    let end = (len - 1) as f32;
    match origin {
        Origin::Left => index as f32 / end,
        Origin::Right => (end - index as f32) / end,
        Origin::Center => {
            let start = (origin_position.clamp(0.0, 1.0) * end).round();
            let maximum = start.max(end - start).max(1.0);
            (index as f32 - start).abs() / maximum
        }
        Origin::Full => unreachable!(),
    }
}

fn gradient(stops: &[GradientStop], value: f32) -> [f32; 3] {
    if stops.is_empty() {
        return [value; 3];
    }
    let mut ordered = stops.to_vec();
    ordered.sort_by(|a, b| a.position.total_cmp(&b.position));
    let value = value.clamp(0.0, 1.0);
    let upper = ordered
        .iter()
        .position(|s| s.position >= value)
        .unwrap_or(ordered.len() - 1);
    if upper == 0 {
        return ordered[0].color.map(|c| c as f32 / 255.0);
    }
    let (a, b) = (&ordered[upper - 1], &ordered[upper]);
    let t = ((value - a.position) / (b.position - a.position).max(f32::EPSILON)).clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        (a.color[i] as f32 + (b.color[i] as f32 - a.color[i] as f32) * t) / 255.0
    })
}

fn color_at(common: &CommonEffect, value: f32, master: f32) -> Rgbw {
    color_at_position(common, value, value, master)
}

fn color_at_position(
    common: &CommonEffect,
    gradient_position: f32,
    intensity: f32,
    master: f32,
) -> Rgbw {
    rgb_to_rgbw(
        gradient(&common.gradient, gradient_position),
        common,
        master * intensity,
    )
}
fn rgb_to_rgbw(mut rgb: [f32; 3], common: &CommonEffect, master: f32) -> Rgbw {
    let scale = (common.brightness * master).clamp(0.0, 1.0);
    let white = rgb.iter().copied().fold(1.0, f32::min) * common.white_mix.clamp(0.0, 1.0);
    for c in &mut rgb {
        *c = (*c - white).max(0.0);
    }
    Rgbw {
        r: (rgb[0] * scale * 255.0).round() as u8,
        g: (rgb[1] * scale * 255.0).round() as u8,
        b: (rgb[2] * scale * 255.0).round() as u8,
        w: (white * scale * 255.0).round() as u8,
    }
}

fn note_wheel_rgb(note: usize) -> [f32; 3] {
    const COLORS: [[u8; 3]; 12] = [
        [255, 55, 55],
        [255, 120, 30],
        [255, 190, 20],
        [210, 255, 30],
        [90, 255, 40],
        [20, 255, 140],
        [10, 235, 255],
        [20, 130, 255],
        [90, 70, 255],
        [170, 50, 255],
        [235, 40, 220],
        [255, 45, 130],
    ];
    COLORS[note % 12].map(|channel| channel as f32 / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn violin_segments_follow_semitones_across_octaves_even_on_short_strips() {
        let effect = Effect::ViolinSegments {
            common: CommonEffect {
                low_hz: 220.0,
                high_hz: 440.0,
                gradient: vec![GradientStop {
                    position: 0.0,
                    color: [255, 100, 30],
                }],
                ..CommonEffect::default()
            },
        };
        let mut renderer = Renderer::default();
        let group = Uuid::new_v4();
        for (note, expected_long, expected_short) in [
            (57, vec![0, 1], vec![0]),
            (63, vec![12, 13], vec![3]),
            (69, vec![24, 25], vec![6]),
            (70, vec![], vec![]),
        ] {
            let snapshot = AudioSnapshot {
                level: 0.25,
                violin_note: Some(note),
                ..AudioSnapshot::default()
            };
            for (len, expected) in [(26, expected_long), (7, expected_short)] {
                let lit: Vec<_> = renderer
                    .render_effect(group, &effect, len, &snapshot, 1.0 / 30.0, 1.0)
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, color)| (color != Rgbw::default()).then_some(index))
                    .collect();
                assert_eq!(lit, expected);
            }
        }
    }

    #[test]
    fn violin_motion_recenters_on_held_notes_and_reacts_to_each_interval() {
        let effect = Effect::ViolinMotion {
            common: CommonEffect::default(),
        };
        let mut renderer = Renderer::default();
        let group = Uuid::new_v4();
        let mut render_note = |note, frames| {
            let snapshot = AudioSnapshot {
                level: 0.25,
                violin_note: note,
                ..AudioSnapshot::default()
            };
            (0..frames)
                .map(|_| renderer.render_effect(group, &effect, 101, &snapshot, 1.0 / 30.0, 1.0))
                .last()
                .unwrap()
                .iter()
                .enumerate()
                .max_by_key(|(_, pixel)| {
                    u16::from(pixel.r) + u16::from(pixel.g) + u16::from(pixel.b)
                })
                .unwrap()
                .0
        };

        assert_eq!(render_note(Some(69), 1), 50);
        let lower = render_note(Some(67), 4);
        assert!(lower < 45);
        let returning = render_note(Some(67), 30);
        assert!((lower..50).contains(&returning) && returning > lower);
        assert!(render_note(Some(65), 4) < returning);
        assert!(render_note(Some(72), 5) > 55);
        render_note(None, 30);
        assert_eq!(render_note(Some(76), 1), 50);
    }

    #[test]
    fn white_extraction() {
        let common = CommonEffect {
            white_mix: 1.0,
            ..Default::default()
        };
        assert_eq!(
            rgb_to_rgbw([1.0, 1.0, 1.0], &common, 1.0),
            Rgbw {
                r: 0,
                g: 0,
                b: 0,
                w: 255
            }
        );
    }
    #[test]
    fn mapping_respects_both_reversals() {
        let sid = Uuid::new_v4();
        let cid = Uuid::new_v4();
        let strip = Strip {
            id: sid,
            name: "s".into(),
            controller_id: cid,
            output_index: None,
            start_index: 10,
            length: 4,
            direction: IndexDirection::Reverse,
            points: vec![Point { x: 0., y: 0. }, Point { x: 1., y: 0. }],
        };
        let map = HashMap::from([(sid, &strip)]);
        let group = LedGroup {
            id: Uuid::new_v4(),
            name: "g".into(),
            spans: vec![GroupSpan {
                strip_id: sid,
                start: 1,
                length: 2,
                reverse: true,
            }],
        };
        assert_eq!(group_mapping(&group, &map), vec![(cid, 11), (cid, 12)]);
    }

    #[test]
    fn mapping_deduplicates_parallel_outputs() {
        let cid = Uuid::new_v4();
        let first = Strip {
            id: Uuid::new_v4(),
            name: "left".into(),
            controller_id: cid,
            output_index: Some(0),
            start_index: 300,
            length: 3,
            direction: IndexDirection::Forward,
            points: vec![Point { x: 0., y: 0. }, Point { x: 1., y: 0. }],
        };
        let second = Strip {
            id: Uuid::new_v4(),
            name: "right".into(),
            output_index: Some(1),
            ..first.clone()
        };
        let map = HashMap::from([(first.id, &first), (second.id, &second)]);
        let group = LedGroup {
            id: Uuid::new_v4(),
            name: "sides".into(),
            spans: vec![
                GroupSpan {
                    strip_id: first.id,
                    start: 0,
                    length: 3,
                    reverse: false,
                },
                GroupSpan {
                    strip_id: second.id,
                    start: 0,
                    length: 3,
                    reverse: false,
                },
            ],
        };

        assert_eq!(
            group_mapping(&group, &map),
            vec![(cid, 300), (cid, 301), (cid, 302)]
        );
    }

    #[test]
    fn amplitude_uses_configurable_origin_and_spatial_gradient() {
        assert_eq!(amplitude_distance(Origin::Center, 0.25, 150, 600), 0.0);
        assert!((amplitude_distance(Origin::Center, 0.25, 0, 600) - 1.0 / 3.0).abs() < 0.002);
        assert_eq!(amplitude_distance(Origin::Center, 0.25, 599, 600), 1.0);

        let common = CommonEffect {
            gradient: vec![
                GradientStop {
                    position: 0.0,
                    color: [255, 0, 0],
                },
                GradientStop {
                    position: 1.0,
                    color: [0, 0, 255],
                },
            ],
            ..Default::default()
        };
        assert_eq!(color_at_position(&common, 0.0, 1.0, 1.0).r, 255);
        assert_eq!(color_at_position(&common, 1.0, 1.0, 1.0).b, 255);
    }

    #[test]
    fn colorchord_allocates_more_leds_to_stronger_notes() {
        let mut chroma = [0.0; 12];
        chroma[0] = 1.0;
        chroma[4] = 0.5;
        let snapshot = AudioSnapshot {
            level: 1.0,
            sample_rate: 48_000,
            spectrum: vec![1.0; crate::dsp::FFT_SIZE / 2],
            colorchord_chroma: chroma,
            ..Default::default()
        };
        let mut colors = [[0; 3]; 12];
        colors[0] = [255, 0, 0];
        colors[4] = [0, 255, 0];
        let effect = Effect::ColorChord {
            common: CommonEffect {
                noise_gate: 0.0,
                ..Default::default()
            },
            note_colors: colors,
            peak_threshold: 0.2,
        };
        let output = Renderer::default().render_effect(
            Uuid::new_v4(),
            &effect,
            30,
            &snapshot,
            1.0 / 30.0,
            1.0,
        );
        let red = output.iter().filter(|pixel| pixel.r > pixel.g).count();
        let green = output.iter().filter(|pixel| pixel.g > pixel.r).count();
        assert!(red > green);
        assert_eq!(red + green, 30);
    }

    #[test]
    fn note_segments_map_notes_to_configured_sections() {
        let mut chroma = [0.0; 12];
        chroma[0] = 1.0;
        chroma[4] = 0.5;
        let snapshot = AudioSnapshot {
            level: 1.0,
            sample_rate: 48_000,
            spectrum: vec![1.0; crate::dsp::FFT_SIZE / 2],
            colorchord_chroma: chroma,
            ..Default::default()
        };
        let mut colors = [[0; 3]; 12];
        colors[0] = [255, 0, 0];
        colors[4] = [0, 255, 0];
        let mut sections = std::array::from_fn(|index| NoteSection {
            start: index as f32 / 12.0,
            end: (index + 1) as f32 / 12.0,
        });
        sections[0] = NoteSection {
            start: 0.0,
            end: 0.5,
        };
        sections[4] = NoteSection {
            start: 0.5,
            end: 1.0,
        };
        let effect = Effect::NoteSegments {
            common: CommonEffect {
                noise_gate: 0.0,
                ..Default::default()
            },
            note_colors: colors,
            note_sections: sections,
            color_mode: NoteColorMode::Custom,
            peak_threshold: 0.2,
        };

        let output = Renderer::default().render_effect(
            Uuid::new_v4(),
            &effect,
            30,
            &snapshot,
            1.0 / 30.0,
            1.0,
        );
        let red = output.iter().filter(|pixel| pixel.r > pixel.g).count();
        let green = output.iter().filter(|pixel| pixel.g > pixel.r).count();
        assert_eq!(red, 15);
        assert_eq!(green, 15);
    }

    #[test]
    fn note_segments_white_mode_uses_only_the_white_channel() {
        let mut chroma = [0.0; 12];
        chroma[0] = 1.0;
        let snapshot = AudioSnapshot {
            level: 1.0,
            sample_rate: 48_000,
            spectrum: vec![1.0; crate::dsp::FFT_SIZE / 2],
            colorchord_chroma: chroma,
            ..Default::default()
        };
        let effect = Effect::NoteSegments {
            common: CommonEffect {
                noise_gate: 0.0,
                ..Default::default()
            },
            note_colors: [[0; 3]; 12],
            note_sections: std::array::from_fn(|_| NoteSection {
                start: 0.0,
                end: 1.0,
            }),
            color_mode: NoteColorMode::White,
            peak_threshold: 0.2,
        };
        let output = Renderer::default().render_effect(
            Uuid::new_v4(),
            &effect,
            8,
            &snapshot,
            1.0 / 30.0,
            1.0,
        );
        assert!(
            output
                .iter()
                .all(|pixel| pixel.w > 0 && pixel.r == 0 && pixel.g == 0 && pixel.b == 0)
        );
    }

    #[test]
    fn noteflow_colorchord_notes_enter_with_tails_behind_them() {
        let snapshot = AudioSnapshot {
            colorchord_notes: vec![9],
            event_id: 1,
            ..Default::default()
        };
        let mut colors = [[0; 3]; 12];
        colors[9] = [255, 0, 0];
        for (origin, edge, adjacent) in [(Origin::Left, 0, 1), (Origin::Right, 20, 19)] {
            let effect = Effect::NoteFlow {
                common: CommonEffect::default(),
                origin,
                speed: 1.0,
                trail: 0.2,
                onset_threshold: 0.25,
                analyzer: NoteAnalyzer::ColorChord,
                trigger: FlowTrigger::Notes,
                beat_division: BeatDivision::Auto,
                color_style: PercussionColorStyle::Solid,
                solid_color: [255, 70, 15],
                note_colors: colors,
            };
            let mut renderer = Renderer::default();
            let group = Uuid::new_v4();

            let output = renderer.render_effect(group, &effect, 21, &snapshot, 0.025, 1.0);
            assert_eq!(output, vec![Rgbw::default(); 21]);

            let output = renderer.render_effect(group, &effect, 21, &snapshot, 0.01, 1.0);
            assert!(output[edge].r > 0);
            assert_eq!(output.iter().filter(|pixel| pixel.r > 0).count(), 1);

            let later =
                renderer.render_effect(group, &effect, 21, &snapshot, 1.5 / 21.0 - 0.01, 1.0);
            assert!(later[edge].r > output[edge].r);
            assert!(later[adjacent].r > later[edge].r);
            assert_eq!(later.iter().filter(|pixel| pixel.r > 0).count(), 2);
        }
    }

    #[test]
    fn percussion_pulses_the_full_strip_with_solid_or_gradient_color() {
        let snapshot = AudioSnapshot {
            bass_event_id: 1,
            bass_strength: 1.0,
            ..Default::default()
        };
        let common = CommonEffect {
            sensitivity: 1.0,
            gradient: vec![
                GradientStop {
                    position: 0.0,
                    color: [255, 0, 0],
                },
                GradientStop {
                    position: 1.0,
                    color: [0, 0, 255],
                },
            ],
            ..Default::default()
        };
        let solid = Effect::Percussion {
            common: common.clone(),
            target: PercussionTarget::Bass,
            color_style: PercussionColorStyle::Solid,
            solid_color: [0, 255, 0],
        };
        let gradient_effect = Effect::Percussion {
            common,
            target: PercussionTarget::Bass,
            color_style: PercussionColorStyle::Gradient,
            solid_color: [0, 255, 0],
        };

        let solid_output =
            Renderer::default().render_effect(Uuid::new_v4(), &solid, 8, &snapshot, 0.0, 1.0);
        assert!(solid_output.iter().all(|pixel| pixel.g == 255));
        let gradient_output = Renderer::default().render_effect(
            Uuid::new_v4(),
            &gradient_effect,
            8,
            &snapshot,
            0.0,
            1.0,
        );
        assert_eq!(gradient_output[0].r, 255);
        assert_eq!(gradient_output[7].b, 255);
    }

    #[test]
    fn beat_effect_filters_ticks_and_decays_without_retriggering() {
        let effect = Effect::Beat {
            common: CommonEffect::default(),
            division: BeatDivision::HalfBeat,
            color_style: PercussionColorStyle::Solid,
            solid_color: [0, 255, 0],
            pulse_decay: 0.1,
        };
        let mut renderer = Renderer::default();
        let group = Uuid::new_v4();
        let ignored = AudioSnapshot {
            beat_event_id: 1,
            beat_strength: 1.0,
            beat_tick: 1,
            ..Default::default()
        };
        assert!(
            renderer
                .render_effect(group, &effect, 8, &ignored, 0.0, 1.0)
                .iter()
                .all(|pixel| *pixel == Rgbw::default())
        );

        let selected = AudioSnapshot {
            beat_event_id: 2,
            beat_strength: 1.0,
            beat_tick: 2,
            ..Default::default()
        };
        let flash = renderer.render_effect(group, &effect, 8, &selected, 0.0, 1.0);
        assert!(flash.iter().all(|pixel| pixel.g == 255));

        let decay = renderer.render_effect(group, &effect, 8, &selected, 0.1, 1.0);
        assert!(decay.iter().all(|pixel| pixel.g > 0 && pixel.g < 255));
        assert_eq!(renderer.states[&group].last_beat_event, 2);
    }

    #[test]
    fn automatic_beat_grid_launches_one_noteflow_particle_per_event() {
        let snapshot = AudioSnapshot {
            beat_event_id: 9,
            beat_strength: 1.0,
            beat_tick: 1,
            beat_auto_division: 4,
            ..Default::default()
        };
        let effect = Effect::NoteFlow {
            common: CommonEffect::default(),
            origin: Origin::Left,
            speed: 0.35,
            trail: 0.2,
            onset_threshold: 0.25,
            analyzer: NoteAnalyzer::AdaptiveFft,
            trigger: FlowTrigger::Beat,
            beat_division: BeatDivision::Auto,
            color_style: PercussionColorStyle::Solid,
            solid_color: [0, 255, 0],
            note_colors: [[0; 3]; 12],
        };
        let mut renderer = Renderer::default();
        let group = Uuid::new_v4();

        renderer.render_effect(group, &effect, 20, &snapshot, 0.0, 1.0);
        assert_eq!(renderer.states[&group].particles.len(), 1);

        let output = renderer.render_effect(group, &effect, 20, &snapshot, 0.1, 1.0);
        assert!(output[0].g > 0);
        assert_eq!(renderer.states[&group].particles.len(), 1);
    }

    #[test]
    fn noteflow_spawns_solid_particle_from_drum_event() {
        let snapshot = AudioSnapshot {
            drum_event_id: 7,
            drum_strength: 1.0,
            ..Default::default()
        };
        let effect = Effect::NoteFlow {
            common: CommonEffect::default(),
            origin: Origin::Left,
            speed: 0.35,
            trail: 0.2,
            onset_threshold: 0.25,
            analyzer: NoteAnalyzer::AdaptiveFft,
            trigger: FlowTrigger::Drums,
            beat_division: BeatDivision::Auto,
            color_style: PercussionColorStyle::Solid,
            solid_color: [0, 255, 0],
            note_colors: [[0; 3]; 12],
        };

        let mut renderer = Renderer::default();
        let group = Uuid::new_v4();
        renderer.render_effect(group, &effect, 20, &snapshot, 0.0, 1.0);
        let output = renderer.render_effect(group, &effect, 20, &snapshot, 0.1, 1.0);
        assert!(output[0].g > 0);
        assert_eq!(output[0].r, 0);
    }
}
