use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Guardrail {
    Off,
    Middle,
    On,
}

impl Guardrail {
    pub fn as_str(self) -> &'static str {
        match self {
            Guardrail::Off => "off",
            Guardrail::Middle => "middle",
            Guardrail::On => "on",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalyzerMode {
    Ollama,
    Stub,
    Off,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AnalyzerConfig {
    pub mode: AnalyzerMode,
    pub url: String,
    pub model: String,
    pub timeout_ms: u64,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        Self {
            mode: AnalyzerMode::Ollama,
            url: "http://192.168.1.149:11434".to_string(),
            model: "gemma4:e4b".to_string(),
            timeout_ms: 5000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Sector {
    pub name: String,
    pub angle_min: f64,
    pub angle_max: f64,
    #[serde(default = "default_radius_min")]
    pub radius_min: f64,
    #[serde(default)]
    pub tone_hint: String,
    #[serde(default)]
    pub behavior_nudge: String,
}

fn default_radius_min() -> f64 {
    1.5
}

impl Sector {
    fn new(name: &str, min: f64, max: f64, tone: &str, nudge: &str) -> Self {
        Self::with_radius(name, min, max, default_radius_min(), tone, nudge)
    }

    fn with_radius(name: &str, min: f64, max: f64, radius_min: f64, tone: &str, nudge: &str) -> Self {
        Self {
            name: name.to_string(),
            angle_min: min,
            angle_max: max,
            radius_min,
            tone_hint: tone.to_string(),
            behavior_nudge: nudge.to_string(),
        }
    }

    pub fn contains(&self, angle_deg: f64) -> bool {
        if self.angle_min <= self.angle_max {
            angle_deg >= self.angle_min && angle_deg < self.angle_max
        } else {
            // Wrapped range, e.g. grumpy 157.5 .. -157.5 across the +/-180 seam.
            angle_deg >= self.angle_min || angle_deg < self.angle_max
        }
    }
}

pub fn default_sectors() -> Vec<Sector> {
    vec![
        // Checked first: strong happy + low arousal reads JARVIS-snarky, not content.
        Sector::with_radius("snarky", -10.0, 22.5, 3.5, "dry off-the-cuff one-liner, never mean", "one snide remark max, then the answer"),
        Sector::new("playful", 22.5, 67.5, "warm and playful, light humor welcome", "offer a small extra idea if it helps"),
        Sector::new("content", -22.5, 22.5, "warm and steady", "keep momentum, suggest the next step"),
        Sector::new("calm", -67.5, -22.5, "calm and unhurried", "keep replies measured"),
        Sector::new("bored", -112.5, -67.5, "a little flat, keep it brief", "suggest something interesting to do"),
        Sector::new("sad", -157.5, -112.5, "subdued and gentle", "check in briefly, do not guilt-trip"),
        Sector::new("grumpy", 157.5, -157.5, "terse and careful, not hostile", "short replies, no extra chatter"),
        Sector::new("angry", 112.5, 157.5, "firm and short, never hostile", "stick to facts, skip pleasantries"),
        Sector::new("anxious", 67.5, 112.5, "focused and a bit tense", "double-check before acting, say what is uncertain"),
    ]
}

pub fn default_events() -> BTreeMap<String, [f64; 2]> {
    BTreeMap::from([
        ("task_success".to_string(), [1.0, 0.5]),
        ("task_failure".to_string(), [-1.0, 1.0]),
        ("error".to_string(), [-0.8, 1.2]),
        ("praise".to_string(), [1.5, 0.5]),
        ("insult".to_string(), [-1.5, 0.8]),
        ("idle".to_string(), [-0.3, -0.8]),
        ("bad_task".to_string(), [-1.2, 0.6]),
        ("good_task".to_string(), [0.8, 0.3]),
    ])
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub agent: String,
    pub state_path: PathBuf,
    pub baseline_valence: f64,
    pub baseline_arousal: f64,
    /// Fraction of the distance toward the analyzer point moved per observe.
    pub drift_step: f64,
    pub decay_half_life_secs: f64,
    pub guardrail: Guardrail,
    pub analyzer: AnalyzerConfig,
    #[serde(default = "default_sectors")]
    pub sectors: Vec<Sector>,
    #[serde(default = "default_events")]
    pub events: BTreeMap<String, [f64; 2]>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            agent: "cobble-jr".to_string(),
            state_path: PathBuf::from("emotion-bubble-state.json"),
            baseline_valence: 3.0,
            baseline_arousal: -2.0,
            drift_step: 0.3,
            decay_half_life_secs: 3600.0,
            guardrail: Guardrail::Middle,
            analyzer: AnalyzerConfig::default(),
            sectors: default_sectors(),
            events: default_events(),
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Config, String> {
        let mut cfg = match path {
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .map_err(|e| format!("read config {}: {e}", p.display()))?;
                toml::from_str(&text).map_err(|e| format!("parse config {}: {e}", p.display()))?
            }
            None => Config::default(),
        };
        cfg.baseline_valence = cfg.baseline_valence.clamp(-10.0, 10.0);
        cfg.baseline_arousal = cfg.baseline_arousal.clamp(-10.0, 10.0);
        cfg.drift_step = cfg.drift_step.clamp(0.0, 1.0);
        if cfg.decay_half_life_secs <= 0.0 {
            cfg.decay_half_life_secs = 3600.0;
        }
        if cfg.sectors.is_empty() {
            cfg.sectors = default_sectors();
        }
        Ok(cfg)
    }

    pub fn sector_for(&self, valence: f64, arousal: f64) -> Option<&Sector> {
        let radius = (valence * valence + arousal * arousal).sqrt();
        let angle = arousal.atan2(valence).to_degrees();
        self.sectors
            .iter()
            .find(|s| radius >= s.radius_min && s.contains(angle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sector_mapping_all_nine() {
        let cfg = Config::default();
        let cases = [
            ((5.0, 5.0), "playful"),
            ((6.0, 0.0), "snarky"),
            ((2.5, 0.0), "content"),
            ((5.0, -5.0), "calm"),
            ((0.0, -6.0), "bored"),
            ((-5.0, -5.0), "sad"),
            ((-6.0, 0.0), "grumpy"),
            ((-5.0, 5.0), "angry"),
            ((0.0, 6.0), "anxious"),
        ];
        for ((v, a), want) in cases {
            assert_eq!(cfg.sector_for(v, a).map(|s| s.name.as_str()), Some(want), "v={v} a={a}");
        }
        // Inside radius_min: neutral, no sector.
        assert!(cfg.sector_for(0.5, 0.5).is_none());
    }

    #[test]
    fn config_add_and_remove_sector() {
        let text = r#"
agent = "test"
[[sectors]]
name = "focused"
angle_min = 45.0
angle_max = 90.0
radius_min = 1.0
tone_hint = "locked in"
"#;
        let cfg: Config = toml::from_str(text).unwrap();
        assert_eq!(cfg.sectors.len(), 1);
        assert_eq!(cfg.sector_for(3.0, 5.0).unwrap().name, "focused");
        // Removed sectors are gone: content direction matches nothing.
        assert!(cfg.sector_for(6.0, 0.0).is_none());
    }
}
