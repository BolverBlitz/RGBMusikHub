use crate::model::{AppConfig, CONFIG_SCHEMA_VERSION};
use anyhow::{Context, Result, bail};
use directories::BaseDirs;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn system() -> Result<Self> {
        let dirs = BaseDirs::new().context("APPDATA-Verzeichnis nicht verfügbar")?;
        Ok(Self {
            path: dirs.config_dir().join("RGBMusikHub").join("config.json"),
        })
    }
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn load(&self) -> Result<AppConfig> {
        if !self.path.exists() {
            return Ok(AppConfig::default());
        }
        let raw = fs::read(&self.path).with_context(|| {
            format!(
                "Konfiguration {} konnte nicht gelesen werden",
                self.path.display()
            )
        })?;
        let mut value: serde_json::Value = serde_json::from_slice(&raw)?;
        let version = value
            .get("schema_version")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        if version > CONFIG_SCHEMA_VERSION {
            bail!("Konfiguration stammt aus einer neueren Programmversion");
        }
        if version < CONFIG_SCHEMA_VERSION {
            let backup = self.path.with_extension(format!("v{version}.bak.json"));
            fs::copy(&self.path, backup)?;
            migrate(&mut value, version)?;
        }
        let mut config: AppConfig = serde_json::from_value(value)?;
        config.normalize_controller_lengths();
        config.validate()?;
        if version < CONFIG_SCHEMA_VERSION {
            self.save(&config)?;
        }
        Ok(config)
    }
    pub fn save(&self, config: &AppConfig) -> Result<()> {
        config.validate()?;
        let parent = self
            .path
            .parent()
            .context("Ungültiger Konfigurationspfad")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, config)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

fn migrate(value: &mut serde_json::Value, from: u32) -> Result<()> {
    if !matches!(from, 1..=9) {
        bail!("Keine Migration für Konfigurationsschema {from} verfügbar");
    }
    let root = value
        .as_object_mut()
        .context("Konfiguration ist kein JSON-Objekt")?;
    root.insert("schema_version".into(), CONFIG_SCHEMA_VERSION.into());
    if let Some(controllers) = root.get_mut("controllers").and_then(|v| v.as_array_mut()) {
        for controller in controllers {
            if let Some(controller) = controller.as_object_mut() {
                let outputs = controller
                    .entry("outputs")
                    .or_insert_with(|| serde_json::Value::Array(vec![]));
                if let Some(outputs) = outputs.as_array_mut() {
                    for (position, output) in outputs.iter_mut().enumerate() {
                        if let Some(output) = output.as_object_mut() {
                            let index = output
                                .get("index")
                                .and_then(|value| value.as_u64())
                                .unwrap_or(position as u64);
                            output.entry("name").or_insert_with(|| {
                                serde_json::Value::String(format!("Ausgang {}", index + 1))
                            });
                        }
                    }
                }
            }
        }
    }
    if let Some(layouts) = root.get_mut("layouts").and_then(|v| v.as_array_mut()) {
        for layout in layouts {
            if let Some(strips) = layout.get_mut("strips").and_then(|v| v.as_array_mut()) {
                for strip in strips {
                    if let Some(strip) = strip.as_object_mut() {
                        strip
                            .entry("output_index")
                            .or_insert(serde_json::Value::Null);
                    }
                }
            }
        }
    }
    if let Some(presets) = root
        .get_mut("presets")
        .and_then(|value| value.as_array_mut())
    {
        for preset in presets {
            let Some(effects) = preset
                .get_mut("effects")
                .and_then(|value| value.as_array_mut())
            else {
                continue;
            };
            for assignment in effects {
                let Some(effect) = assignment
                    .get_mut("effect")
                    .and_then(|value| value.as_object_mut())
                else {
                    continue;
                };
                if effect.get("type").and_then(|value| value.as_str()) != Some("note_flow") {
                    continue;
                }
                if from < 4 {
                    let old = effect
                        .get("onset_threshold")
                        .and_then(|value| value.as_f64())
                        .unwrap_or(0.002);
                    let normalized = (0.1 + old.clamp(0.0, 0.02) / 0.02 * 0.7).clamp(0.1, 0.8);
                    effect.insert("onset_threshold".into(), normalized.into());
                }
                effect
                    .entry("analyzer")
                    .or_insert_with(|| serde_json::Value::String("adaptive_fft".into()));
                effect
                    .entry("trigger")
                    .or_insert_with(|| serde_json::Value::String("notes".into()));
                effect
                    .entry("beat_division")
                    .or_insert_with(|| serde_json::Value::String("auto".into()));
                effect
                    .entry("color_style")
                    .or_insert_with(|| serde_json::Value::String("solid".into()));
                effect
                    .entry("solid_color")
                    .or_insert_with(|| serde_json::json!([255, 70, 15]));
                if from == 6
                    && effect.get("trigger").and_then(|value| value.as_str()) == Some("kick")
                {
                    effect.insert("trigger".into(), "bass".into());
                }
            }
        }
    }
    if from == 6
        && let Some(presets) = root
            .get_mut("presets")
            .and_then(|value| value.as_array_mut())
    {
        for preset in presets {
            let Some(effects) = preset
                .get_mut("effects")
                .and_then(|value| value.as_array_mut())
            else {
                continue;
            };
            for assignment in effects {
                let Some(effect) = assignment
                    .get_mut("effect")
                    .and_then(|value| value.as_object_mut())
                else {
                    continue;
                };
                if effect.get("type").and_then(|value| value.as_str()) == Some("percussion")
                    && effect.get("target").and_then(|value| value.as_str()) == Some("kick")
                {
                    effect.insert("target".into(), "bass".into());
                }
            }
        }
    }
    if from == 9
        && let Some(presets) = root
            .get_mut("presets")
            .and_then(|value| value.as_array_mut())
    {
        let sections = serde_json::Value::Array(
            (0..12)
                .map(|index| {
                    serde_json::json!({
                        "start": index as f32 / 12.0,
                        "end": (index + 1) as f32 / 12.0
                    })
                })
                .collect(),
        );
        for effect in presets
            .iter_mut()
            .filter_map(|preset| preset.get_mut("effects")?.as_array_mut())
            .flatten()
            .filter_map(|assignment| assignment.get_mut("effect")?.as_object_mut())
            .filter(|effect| {
                effect.get("type").and_then(|value| value.as_str()) == Some("color_chord")
            })
        {
            effect.insert(
                "type".into(),
                serde_json::Value::String("note_segments".into()),
            );
            effect
                .entry("color_mode")
                .or_insert_with(|| serde_json::Value::String("color_wheel".into()));
            effect
                .entry("note_sections")
                .or_insert_with(|| sections.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        store.save(&AppConfig::default()).unwrap();
        assert_eq!(store.load().unwrap(), AppConfig::default());
    }

    #[test]
    fn migrates_v1_controller_and_strips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut old = serde_json::to_value(AppConfig::default()).unwrap();
        old["schema_version"] = 1.into();
        fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        let store = ConfigStore::at(&path);

        let loaded = store.load().unwrap();

        assert_eq!(loaded.schema_version, CONFIG_SCHEMA_VERSION);
        assert!(path.with_extension("v1.bak.json").exists());
    }

    #[test]
    fn migrates_v2_output_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let old = serde_json::json!({
            "schema_version": 2,
            "controllers": [{
                "id": uuid::Uuid::new_v4(), "name": "WLED", "host": "wled.local",
                "udp_port": 21324, "led_count": 30, "color_mode": "rgb",
                "outputs": [{"index": 0, "start_index": 0, "length": 30, "pins": [2], "reversed": false, "led_type": 22}]
            }],
            "layouts": [], "presets": [], "active_layout_id": null, "active_preset_id": null
        });
        fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();

        let loaded = ConfigStore::at(&path).load().unwrap();

        assert_eq!(loaded.controllers[0].outputs[0].name, "Ausgang 1");
        assert!(path.with_extension("v2.bak.json").exists());
    }

    #[test]
    fn migrates_v3_onset_threshold_to_normalized_scale() {
        let mut old = serde_json::json!({
            "schema_version": 3,
            "presets": [{"effects": [{"effect": {
                "type": "note_flow", "onset_threshold": 0.002
            }}]}]
        });

        migrate(&mut old, 3).unwrap();

        assert_eq!(old["schema_version"], 10);
        let threshold = old["presets"][0]["effects"][0]["effect"]["onset_threshold"]
            .as_f64()
            .unwrap();
        assert!((threshold - 0.17).abs() < 0.0001);
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["analyzer"],
            "adaptive_fft"
        );
    }

    #[test]
    fn migrates_v4_without_rescaling_the_normalized_threshold() {
        let mut old = serde_json::json!({
            "schema_version": 4,
            "presets": [{"effects": [{"effect": {
                "type": "note_flow", "onset_threshold": 0.25
            }}]}]
        });

        migrate(&mut old, 4).unwrap();

        assert_eq!(old["schema_version"], 10);
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["onset_threshold"],
            0.25
        );
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["analyzer"],
            "adaptive_fft"
        );
    }

    #[test]
    fn migrates_v5_noteflow_as_note_trigger() {
        let mut old = serde_json::json!({
            "schema_version": 5,
            "presets": [{"effects": [{"effect": {
                "type": "note_flow", "onset_threshold": 0.25,
                "analyzer": "color_chord"
            }}]}]
        });

        migrate(&mut old, 5).unwrap();

        assert_eq!(old["schema_version"], 10);
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["trigger"],
            "notes"
        );
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["color_style"],
            "solid"
        );
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["solid_color"],
            serde_json::json!([255, 70, 15])
        );
    }

    #[test]
    fn migrates_v6_kick_selections_to_bass() {
        let mut old = serde_json::json!({
            "schema_version": 6,
            "presets": [{"effects": [
                {"effect": {"type": "note_flow", "trigger": "kick"}},
                {"effect": {"type": "percussion", "target": "kick"}}
            ]}]
        });

        migrate(&mut old, 6).unwrap();

        assert_eq!(old["schema_version"], 10);
        assert_eq!(old["presets"][0]["effects"][0]["effect"]["trigger"], "bass");
        assert_eq!(old["presets"][0]["effects"][1]["effect"]["target"], "bass");
    }

    #[test]
    fn migrates_v7_noteflow_with_automatic_beat_division_without_changing_trigger() {
        let mut old = serde_json::json!({
            "schema_version": 7,
            "presets": [{"effects": [{"effect": {
                "type": "note_flow", "trigger": "notes", "onset_threshold": 0.25
            }}]}]
        });

        migrate(&mut old, 7).unwrap();

        assert_eq!(old["schema_version"], 10);
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["trigger"],
            "notes"
        );
        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["beat_division"],
            "auto"
        );
    }

    #[test]
    fn migrates_v9_segment_style_colorchord_to_note_segments() {
        let mut old = serde_json::json!({
            "schema_version": 9,
            "presets": [{"effects": [{"effect": {
                "type": "color_chord",
                "peak_threshold": 0.24
            }}]}]
        });

        migrate(&mut old, 9).unwrap();

        let effect = &old["presets"][0]["effects"][0]["effect"];
        assert_eq!(old["schema_version"], 10);
        assert_eq!(effect["type"], "note_segments");
        assert_eq!(effect["color_mode"], "color_wheel");
        assert_eq!(effect["note_sections"].as_array().unwrap().len(), 12);
        assert_eq!(effect["note_sections"][0]["start"], 0.0);
        assert_eq!(effect["note_sections"][11]["end"], 1.0);
    }

    #[test]
    fn keeps_original_v8_colorchord_as_colorchord() {
        let mut old = serde_json::json!({
            "schema_version": 8,
            "presets": [{"effects": [{"effect": {
                "type": "color_chord",
                "peak_threshold": 0.24
            }}]}]
        });

        migrate(&mut old, 8).unwrap();

        assert_eq!(
            old["presets"][0]["effects"][0]["effect"]["type"],
            "color_chord"
        );
        assert!(
            old["presets"][0]["effects"][0]["effect"]
                .get("note_sections")
                .is_none()
        );
    }
}
