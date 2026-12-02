use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const CONFIG_SCHEMA_VERSION: u32 = 10;
pub const MAX_LEDS_PER_CONTROLLER: u16 = 16_384;

fn default_udp_port() -> u16 {
    21_324
}
fn default_fps() -> u8 {
    30
}
fn default_brightness() -> f32 {
    1.0
}
fn default_origin_position() -> f32 {
    0.5
}
fn default_colorchord_peak_threshold() -> f32 {
    0.24
}
fn default_note_sections() -> [NoteSection; 12] {
    std::array::from_fn(|index| NoteSection {
        start: index as f32 / 12.0,
        end: (index + 1) as f32 / 12.0,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Rgb,
    Rgbw,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Controller {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    #[serde(default = "default_udp_port")]
    pub udp_port: u16,
    pub led_count: u16,
    pub color_mode: ColorMode,
    #[serde(default)]
    pub outputs: Vec<ControllerOutput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ControllerOutput {
    pub index: u8,
    #[serde(default)]
    pub name: String,
    pub start_index: u16,
    pub length: u16,
    #[serde(default)]
    pub pins: Vec<u8>,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default)]
    pub led_type: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IndexDirection {
    Forward,
    Reverse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Strip {
    pub id: Uuid,
    pub name: String,
    pub controller_id: Uuid,
    #[serde(default)]
    pub output_index: Option<u8>,
    pub start_index: u16,
    pub length: u16,
    pub direction: IndexDirection,
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GroupSpan {
    pub strip_id: Uuid,
    pub start: u16,
    pub length: u16,
    #[serde(default)]
    pub reverse: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LedGroup {
    pub id: Uuid,
    pub name: String,
    pub spans: Vec<GroupSpan>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Layout {
    pub id: Uuid,
    pub name: String,
    pub strips: Vec<Strip>,
    pub groups: Vec<LedGroup>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Left,
    Right,
    Center,
    Full,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpectrumMapping {
    Linear,
    Mirror,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoteAnalyzer {
    #[default]
    AdaptiveFft,
    ColorChord,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlowTrigger {
    #[default]
    Notes,
    Bass,
    Drums,
    Both,
    Beat,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BeatDivision {
    Beat,
    HalfBeat,
    QuarterBeat,
    #[default]
    Auto,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PercussionTarget {
    Bass,
    Drums,
    #[default]
    Both,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PercussionColorStyle {
    #[default]
    Solid,
    Gradient,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoteColorMode {
    #[default]
    ColorWheel,
    Custom,
    White,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct NoteSection {
    pub start: f32,
    pub end: f32,
}

fn default_percussion_color() -> [u8; 3] {
    [255, 70, 15]
}

fn default_beat_decay() -> f32 {
    0.10
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GradientStop {
    pub position: f32,
    pub color: [u8; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommonEffect {
    pub low_hz: f32,
    pub high_hz: f32,
    pub sensitivity: f32,
    pub noise_gate: f32,
    pub attack: f32,
    pub release: f32,
    pub brightness: f32,
    pub white_mix: f32,
    pub gradient: Vec<GradientStop>,
}

impl Default for CommonEffect {
    fn default() -> Self {
        Self {
            low_hz: 20.0,
            high_hz: 20_000.0,
            sensitivity: 1.0,
            noise_gate: 0.01,
            attack: 0.65,
            release: 0.18,
            brightness: 1.0,
            white_mix: 0.0,
            gradient: vec![
                GradientStop {
                    position: 0.0,
                    color: [0, 0, 0],
                },
                GradientStop {
                    position: 0.35,
                    color: [0, 80, 255],
                },
                GradientStop {
                    position: 0.7,
                    color: [180, 0, 255],
                },
                GradientStop {
                    position: 1.0,
                    color: [255, 40, 0],
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    Amplitude {
        common: CommonEffect,
        origin: Origin,
        #[serde(default = "default_origin_position")]
        origin_position: f32,
    },
    Spectrum {
        common: CommonEffect,
        mapping: SpectrumMapping,
    },
    ColorChord {
        common: CommonEffect,
        note_colors: [[u8; 3]; 12],
        #[serde(default = "default_colorchord_peak_threshold")]
        peak_threshold: f32,
    },
    NoteSegments {
        common: CommonEffect,
        note_colors: [[u8; 3]; 12],
        #[serde(default = "default_note_sections")]
        note_sections: [NoteSection; 12],
        #[serde(default)]
        color_mode: NoteColorMode,
        #[serde(default = "default_colorchord_peak_threshold")]
        peak_threshold: f32,
    },
    ViolinSegments {
        common: CommonEffect,
    },
    ViolinMotion {
        common: CommonEffect,
    },
    Percussion {
        common: CommonEffect,
        #[serde(default)]
        target: PercussionTarget,
        #[serde(default)]
        color_style: PercussionColorStyle,
        #[serde(default = "default_percussion_color")]
        solid_color: [u8; 3],
    },
    Beat {
        common: CommonEffect,
        #[serde(default)]
        division: BeatDivision,
        #[serde(default)]
        color_style: PercussionColorStyle,
        #[serde(default = "default_percussion_color")]
        solid_color: [u8; 3],
        #[serde(default = "default_beat_decay")]
        pulse_decay: f32,
    },
    NoteFlow {
        common: CommonEffect,
        origin: Origin,
        speed: f32,
        trail: f32,
        onset_threshold: f32,
        #[serde(default)]
        analyzer: NoteAnalyzer,
        #[serde(default)]
        trigger: FlowTrigger,
        #[serde(default)]
        beat_division: BeatDivision,
        #[serde(default)]
        color_style: PercussionColorStyle,
        #[serde(default = "default_percussion_color")]
        solid_color: [u8; 3],
        note_colors: [[u8; 3]; 12],
    },
}

impl Effect {
    pub fn amplitude() -> Self {
        Self::Amplitude {
            common: CommonEffect::default(),
            origin: Origin::Center,
            origin_position: default_origin_position(),
        }
    }
    pub fn common(&self) -> &CommonEffect {
        match self {
            Self::Amplitude { common, .. }
            | Self::Spectrum { common, .. }
            | Self::ColorChord { common, .. }
            | Self::NoteSegments { common, .. }
            | Self::ViolinSegments { common }
            | Self::ViolinMotion { common }
            | Self::Percussion { common, .. }
            | Self::Beat { common, .. }
            | Self::NoteFlow { common, .. } => common,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GroupEffect {
    pub group_id: Uuid,
    pub effect: Effect,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub id: Uuid,
    pub layout_id: Uuid,
    pub name: String,
    #[serde(default = "default_fps")]
    pub fps: u8,
    #[serde(default = "default_brightness")]
    pub master_brightness: f32,
    pub effects: Vec<GroupEffect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioSettings {
    #[serde(default = "default_true")]
    pub follow_default: bool,
    pub endpoint_id: Option<String>,
    #[serde(default = "default_input_gain")]
    pub input_gain: f32,
}
fn default_true() -> bool {
    true
}
fn default_input_gain() -> f32 {
    4.0
}
impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            follow_default: true,
            endpoint_id: None,
            input_gain: default_input_gain(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    pub schema_version: u32,
    pub controllers: Vec<Controller>,
    pub layouts: Vec<Layout>,
    pub presets: Vec<Preset>,
    pub active_layout_id: Option<Uuid>,
    pub active_preset_id: Option<Uuid>,
    #[serde(default)]
    pub audio: AudioSettings,
    #[serde(default)]
    pub autostart: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            controllers: vec![],
            layouts: vec![],
            presets: vec![],
            active_layout_id: None,
            active_preset_id: None,
            audio: AudioSettings::default(),
            autostart: false,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ValidationError {
    #[error("Die Audio-Eingangsverstärkung ist ungültig")]
    InvalidAudioGain,
    #[error("Controller {0} hat eine ungültige LED-Anzahl")]
    ControllerLedCount(String),
    #[error("Controller-Ausgang {0} besitzt einen ungültigen LED-Bereich")]
    ControllerOutput(String),
    #[error("Strip {0} verweist auf einen unbekannten Controller")]
    UnknownController(String),
    #[error("Strip {0} liegt außerhalb des Controller-Bereichs")]
    StripOutOfBounds(String),
    #[error("Strip {0} passt nicht zum gewählten Controller-Ausgang")]
    StripOutputMismatch(String),
    #[error("Physische LED-Bereiche überlappen sich auf Controller {0}")]
    StripOverlap(String),
    #[error("Gruppe {0} enthält einen ungültigen Strip-Bereich")]
    InvalidGroupSpan(String),
    #[error("LED {0} ist mehreren Gruppen zugeordnet")]
    GroupOverlap(String),
    #[error("Preset {0} ist ungültig")]
    InvalidPreset(String),
}

impl AppConfig {
    pub fn normalize_controller_lengths(&mut self) {
        for controller in &mut self.controllers {
            if let Some(required) = controller
                .outputs
                .iter()
                .map(|output| output.start_index.saturating_add(output.length))
                .max()
            {
                controller.led_count = controller.led_count.max(required);
            }
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(ValidationError::InvalidPreset(
                "Unbekannte Schema-Version".into(),
            ));
        }
        if !self.audio.input_gain.is_finite() || !(0.25..=16.0).contains(&self.audio.input_gain) {
            return Err(ValidationError::InvalidAudioGain);
        }
        let controllers: HashMap<_, _> = self.controllers.iter().map(|c| (c.id, c)).collect();
        for c in &self.controllers {
            if c.led_count == 0 || c.led_count > MAX_LEDS_PER_CONTROLLER {
                return Err(ValidationError::ControllerLedCount(c.name.clone()));
            }
            let mut output_indices = HashSet::new();
            for output in &c.outputs {
                if output.length == 0
                    || output.start_index.saturating_add(output.length) > c.led_count
                    || !output_indices.insert(output.index)
                {
                    return Err(ValidationError::ControllerOutput(format!(
                        "{} / Ausgang {}",
                        c.name,
                        output.index + 1
                    )));
                }
            }
        }
        for layout in &self.layouts {
            let mut occupied: HashMap<(Uuid, u16), HashSet<Option<u8>>> = HashMap::new();
            for strip in &layout.strips {
                let c = controllers
                    .get(&strip.controller_id)
                    .ok_or_else(|| ValidationError::UnknownController(strip.name.clone()))?;
                if strip.length == 0
                    || strip.points.len() < 2
                    || strip.start_index.saturating_add(strip.length) > c.led_count
                {
                    return Err(ValidationError::StripOutOfBounds(strip.name.clone()));
                }
                if let Some(output_index) = strip.output_index {
                    let Some(output) = c.outputs.iter().find(|o| o.index == output_index) else {
                        return Err(ValidationError::StripOutputMismatch(strip.name.clone()));
                    };
                    let strip_end = strip.start_index.saturating_add(strip.length);
                    let output_end = output.start_index.saturating_add(output.length);
                    if strip.start_index < output.start_index || strip_end > output_end {
                        return Err(ValidationError::StripOutputMismatch(strip.name.clone()));
                    }
                }
                for i in strip.start_index..strip.start_index + strip.length {
                    let outputs = occupied.entry((c.id, i)).or_default();
                    let conflicts = match strip.output_index {
                        Some(output) => outputs.contains(&None) || outputs.contains(&Some(output)),
                        None => !outputs.is_empty(),
                    };
                    if conflicts {
                        return Err(ValidationError::StripOverlap(c.name.clone()));
                    }
                    outputs.insert(strip.output_index);
                }
            }
            let strips: HashMap<_, _> = layout.strips.iter().map(|s| (s.id, s)).collect();
            let mut assigned = HashSet::new();
            let mut logical_groups: HashMap<(Uuid, u16), Uuid> = HashMap::new();
            for group in &layout.groups {
                for span in &group.spans {
                    let strip = strips
                        .get(&span.strip_id)
                        .ok_or_else(|| ValidationError::InvalidGroupSpan(group.name.clone()))?;
                    if span.length == 0 || span.start.saturating_add(span.length) > strip.length {
                        return Err(ValidationError::InvalidGroupSpan(group.name.clone()));
                    }
                    for local in span.start..span.start + span.length {
                        if !assigned.insert((strip.id, local)) {
                            return Err(ValidationError::GroupOverlap(format!(
                                "{}:{}",
                                strip.name, local
                            )));
                        }
                        let physical = match strip.direction {
                            IndexDirection::Forward => strip.start_index + local,
                            IndexDirection::Reverse => strip.start_index + strip.length - 1 - local,
                        };
                        let logical = (strip.controller_id, physical);
                        if logical_groups
                            .insert(logical, group.id)
                            .is_some_and(|owner| owner != group.id)
                        {
                            return Err(ValidationError::GroupOverlap(format!(
                                "{}:{}",
                                strip.name, local
                            )));
                        }
                    }
                }
            }
        }
        for preset in &self.presets {
            let Some(layout) = self.layouts.iter().find(|l| l.id == preset.layout_id) else {
                return Err(ValidationError::InvalidPreset(preset.name.clone()));
            };
            let group_ids: HashSet<_> = layout.groups.iter().map(|g| g.id).collect();
            if !matches!(preset.fps, 15 | 20 | 25 | 30)
                || !(0.0..=1.0).contains(&preset.master_brightness)
                || preset
                    .effects
                    .iter()
                    .any(|e| !group_ids.contains(&e.group_id))
                || preset.effects.iter().any(|assignment| {
                    let common = assignment.effect.common();
                    let invalid_common = !common.low_hz.is_finite()
                        || !common.high_hz.is_finite()
                        || common.low_hz < 1.0
                        || common.high_hz <= common.low_hz
                        || common.high_hz > 24_000.0
                        || !common.sensitivity.is_finite()
                        || !(0.0..=4.0).contains(&common.sensitivity)
                        || !common.noise_gate.is_finite()
                        || !(0.0..=1.0).contains(&common.noise_gate)
                        || !common.attack.is_finite()
                        || !(0.0..=1.0).contains(&common.attack)
                        || !common.release.is_finite()
                        || !(0.0..=1.0).contains(&common.release)
                        || !common.brightness.is_finite()
                        || !(0.0..=1.0).contains(&common.brightness)
                        || !common.white_mix.is_finite()
                        || !(0.0..=1.0).contains(&common.white_mix)
                        || common.gradient.iter().any(|stop| {
                            !stop.position.is_finite() || !(0.0..=1.0).contains(&stop.position)
                        });
                    invalid_common
                        || matches!(
                            &assignment.effect,
                            Effect::Amplitude {
                                origin_position,
                                ..
                            } if !origin_position.is_finite()
                                || !(0.0..=1.0).contains(origin_position)
                        )
                        || matches!(
                            &assignment.effect,
                            Effect::ColorChord { peak_threshold, .. }
                                if !peak_threshold.is_finite()
                                    || !(0.05..=1.0).contains(peak_threshold)
                        )
                        || matches!(
                            &assignment.effect,
                            Effect::NoteSegments { peak_threshold, note_sections, .. }
                                if !peak_threshold.is_finite()
                                    || !(0.05..=1.0).contains(peak_threshold)
                                    || note_sections.iter().any(|section| {
                                        !section.start.is_finite()
                                            || !section.end.is_finite()
                                            || !(0.0..1.0).contains(&section.start)
                                            || !(0.0..=1.0).contains(&section.end)
                                            || section.end <= section.start
                                    })
                        )
                        || matches!(
                            &assignment.effect,
                            Effect::Beat { pulse_decay, .. }
                                if !pulse_decay.is_finite()
                                    || !(0.03..=0.5).contains(pulse_decay)
                        )
                        || matches!(
                            &assignment.effect,
                            Effect::NoteFlow { speed, trail, onset_threshold, .. }
                                if !speed.is_finite() || !(0.0..=1.5).contains(speed)
                                    || !trail.is_finite() || !(0.0..=0.5).contains(trail)
                                    || !onset_threshold.is_finite()
                                    || !(0.05..=1.0).contains(onset_threshold)
                        )
                })
            {
                return Err(ValidationError::InvalidPreset(preset.name.clone()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with_strip() -> (AppConfig, Uuid, Uuid) {
        let controller_id = Uuid::new_v4();
        let strip_id = Uuid::new_v4();
        let mut config = AppConfig::default();
        config.controllers.push(Controller {
            id: controller_id,
            name: "WLED".into(),
            host: "127.0.0.1".into(),
            udp_port: 21324,
            led_count: 30,
            color_mode: ColorMode::Rgb,
            outputs: vec![],
        });
        config.layouts.push(Layout {
            id: Uuid::new_v4(),
            name: "U".into(),
            strips: vec![Strip {
                id: strip_id,
                name: "U".into(),
                controller_id,
                output_index: None,
                start_index: 0,
                length: 30,
                direction: IndexDirection::Forward,
                points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }],
            }],
            groups: vec![],
        });
        (config, controller_id, strip_id)
    }

    #[test]
    fn rejects_overlapping_group_spans() {
        let (mut config, _, strip_id) = config_with_strip();
        config.layouts[0].groups = vec![
            LedGroup {
                id: Uuid::new_v4(),
                name: "A".into(),
                spans: vec![GroupSpan {
                    strip_id,
                    start: 0,
                    length: 20,
                    reverse: false,
                }],
            },
            LedGroup {
                id: Uuid::new_v4(),
                name: "B".into(),
                spans: vec![GroupSpan {
                    strip_id,
                    start: 19,
                    length: 5,
                    reverse: false,
                }],
            },
        ];
        assert!(matches!(
            config.validate(),
            Err(ValidationError::GroupOverlap(_))
        ));
    }

    #[test]
    fn accepts_disjoint_u_groups() {
        let (mut config, _, strip_id) = config_with_strip();
        config.layouts[0].groups = vec![
            LedGroup {
                id: Uuid::new_v4(),
                name: "Seiten".into(),
                spans: vec![
                    GroupSpan {
                        strip_id,
                        start: 0,
                        length: 10,
                        reverse: false,
                    },
                    GroupSpan {
                        strip_id,
                        start: 20,
                        length: 10,
                        reverse: false,
                    },
                ],
            },
            LedGroup {
                id: Uuid::new_v4(),
                name: "Bass".into(),
                spans: vec![GroupSpan {
                    strip_id,
                    start: 10,
                    length: 10,
                    reverse: false,
                }],
            },
        ];
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn validates_strip_against_selected_gpio_output() {
        let (mut config, _, _) = config_with_strip();
        config.controllers[0].outputs = vec![ControllerOutput {
            index: 2,
            name: "Rechte Seite".into(),
            start_index: 10,
            length: 10,
            pins: vec![16],
            reversed: false,
            led_type: 22,
        }];
        let strip = &mut config.layouts[0].strips[0];
        strip.output_index = Some(2);
        strip.start_index = 10;
        strip.length = 10;
        assert_eq!(config.validate(), Ok(()));

        config.layouts[0].strips[0].start_index = 9;
        assert!(matches!(
            config.validate(),
            Err(ValidationError::StripOutputMismatch(_))
        ));
    }

    #[test]
    fn accepts_parallel_gpio_outputs_with_the_same_logical_range() {
        let mut config = AppConfig::default();
        let controller_id = Uuid::new_v4();
        config.controllers.push(Controller {
            id: controller_id,
            name: "WLED-Gledopto".into(),
            host: "wled.local".into(),
            udp_port: 21_324,
            led_count: 300,
            color_mode: ColorMode::Rgb,
            outputs: vec![
                ControllerOutput {
                    index: 0,
                    name: "Unterseite".into(),
                    start_index: 0,
                    length: 300,
                    pins: vec![2],
                    reversed: false,
                    led_type: 22,
                },
                ControllerOutput {
                    index: 1,
                    name: "Links".into(),
                    start_index: 300,
                    length: 300,
                    pins: vec![4],
                    reversed: false,
                    led_type: 22,
                },
                ControllerOutput {
                    index: 2,
                    name: "Rechts".into(),
                    start_index: 300,
                    length: 300,
                    pins: vec![16],
                    reversed: true,
                    led_type: 22,
                },
            ],
        });
        let strips: Vec<_> = config.controllers[0]
            .outputs
            .iter()
            .map(|output| Strip {
                id: Uuid::new_v4(),
                name: output.name.clone(),
                controller_id,
                output_index: Some(output.index),
                start_index: output.start_index,
                length: output.length,
                direction: if output.reversed {
                    IndexDirection::Reverse
                } else {
                    IndexDirection::Forward
                },
                points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }],
            })
            .collect();
        config.layouts.push(Layout {
            id: Uuid::new_v4(),
            name: "U".into(),
            groups: vec![
                LedGroup {
                    id: Uuid::new_v4(),
                    name: "Bass".into(),
                    spans: vec![GroupSpan {
                        strip_id: strips[0].id,
                        start: 0,
                        length: 300,
                        reverse: false,
                    }],
                },
                LedGroup {
                    id: Uuid::new_v4(),
                    name: "Seiten".into(),
                    spans: vec![
                        GroupSpan {
                            strip_id: strips[1].id,
                            start: 0,
                            length: 300,
                            reverse: false,
                        },
                        GroupSpan {
                            strip_id: strips[2].id,
                            start: 0,
                            length: 300,
                            reverse: false,
                        },
                    ],
                },
            ],
            strips,
        });

        config.normalize_controller_lengths();
        assert_eq!(config.controllers[0].led_count, 600);
        assert_eq!(config.validate(), Ok(()));
    }
}
