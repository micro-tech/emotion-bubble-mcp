use crate::config::{Config, Guardrail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BubbleState {
    pub valence: f64,
    pub arousal: f64,
    pub updated_unix: i64,
}

#[derive(Debug, Clone)]
pub struct Bubble {
    pub state: BubbleState,
}

impl Bubble {
    pub fn at_baseline(cfg: &Config, now: i64) -> Self {
        Self {
            state: BubbleState {
                valence: cfg.baseline_valence,
                arousal: cfg.baseline_arousal,
                updated_unix: now,
            },
        }
    }

    /// Load persisted state and apply decay for the time spent off.
    /// Missing/corrupt file falls back to baseline, never an error.
    pub fn load(cfg: &Config, now: i64) -> Self {
        let mut bubble = std::fs::read_to_string(&cfg.state_path)
            .ok()
            .and_then(|text| serde_json::from_str::<BubbleState>(&text).ok())
            .map(|state| Bubble { state })
            .unwrap_or_else(|| Bubble::at_baseline(cfg, now));
        bubble.decay(cfg, now);
        bubble
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create state dir {}: {e}", parent.display()))?;
            }
        }
        let text = serde_json::to_string_pretty(&self.state).map_err(|e| e.to_string())?;
        // Write-then-rename so a crash mid-write cannot corrupt the state.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("rename state: {e}"))
    }

    pub fn decay(&mut self, cfg: &Config, now: i64) {
        let dt = (now - self.state.updated_unix).max(0) as f64;
        if dt > 0.0 {
            let factor = 0.5_f64.powf(dt / cfg.decay_half_life_secs);
            self.state.valence =
                cfg.baseline_valence + (self.state.valence - cfg.baseline_valence) * factor;
            self.state.arousal =
                cfg.baseline_arousal + (self.state.arousal - cfg.baseline_arousal) * factor;
        }
        self.state.updated_unix = now;
        self.clamp();
    }

    /// Drift a configured fraction of the way toward the analyzer point.
    pub fn drift_toward(&mut self, cfg: &Config, target_v: f64, target_a: f64, now: i64) {
        self.decay(cfg, now);
        let step = cfg.drift_step;
        self.state.valence += (target_v.clamp(-10.0, 10.0) - self.state.valence) * step;
        self.state.arousal += (target_a.clamp(-10.0, 10.0) - self.state.arousal) * step;
        self.state.updated_unix = now;
        self.clamp();
    }

    pub fn apply_event(&mut self, cfg: &Config, kind: &str, now: i64) -> bool {
        self.decay(cfg, now);
        match cfg.events.get(kind) {
            Some([dv, da]) => {
                self.state.valence += dv;
                self.state.arousal += da;
                self.state.updated_unix = now;
                self.clamp();
                true
            }
            None => false,
        }
    }

    pub fn reset(&mut self, cfg: &Config, now: i64) {
        *self = Bubble::at_baseline(cfg, now);
    }

    fn clamp(&mut self) {
        self.state.valence = self.state.valence.clamp(-10.0, 10.0);
        self.state.arousal = self.state.arousal.clamp(-10.0, 10.0);
    }

    pub fn sector_name(&self, cfg: &Config) -> String {
        cfg.sector_for(self.state.valence, self.state.arousal)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "neutral".to_string())
    }

    /// State as reported to the agent. Guardrail decides what rides along:
    /// off = numbers only, middle = + tone hint, on = + behavior nudge.
    /// Mood colors tone only; it never overrides task logic.
    pub fn report(&self, cfg: &Config) -> Value {
        let v = self.state.valence;
        let a = self.state.arousal;
        let sector = cfg.sector_for(v, a);
        let mut out = json!({
            "agent": cfg.agent,
            "valence": round2(v),
            "arousal": round2(a),
            "radius": round2((v * v + a * a).sqrt()),
            "angle_deg": round2(a.atan2(v).to_degrees()),
            "sector": sector.map(|s| s.name.clone()).unwrap_or_else(|| "neutral".into()),
            "baseline": [cfg.baseline_valence, cfg.baseline_arousal],
            "guardrail": cfg.guardrail.as_str(),
            "updated_unix": self.state.updated_unix,
        });
        if cfg.guardrail != Guardrail::Off {
            if let Some(s) = sector {
                if !s.tone_hint.is_empty() {
                    out["tone_hint"] = json!(s.tone_hint);
                }
            }
        }
        if cfg.guardrail == Guardrail::On {
            if let Some(s) = sector {
                if !s.behavior_nudge.is_empty() {
                    out["behavior_nudge"] = json!(s.behavior_nudge);
                }
            }
        }
        out
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    #[test]
    fn drift_moves_fraction_toward_target() {
        let c = cfg(); // baseline (3,-2), step 0.3
        let mut b = Bubble::at_baseline(&c, 1000);
        b.drift_toward(&c, 10.0, 10.0, 1000);
        assert!((b.state.valence - 5.1).abs() < 1e-9);
        assert!((b.state.arousal - 1.6).abs() < 1e-9);
    }

    #[test]
    fn decay_halves_distance_to_baseline() {
        let c = cfg(); // half-life 3600
        let mut b = Bubble {
            state: BubbleState { valence: 9.0, arousal: 6.0, updated_unix: 0 },
        };
        b.decay(&c, 3600);
        assert!((b.state.valence - 6.0).abs() < 1e-9); // 3 + (9-3)/2
        assert!((b.state.arousal - 2.0).abs() < 1e-9); // -2 + (6+2)/2
    }

    #[test]
    fn persistence_round_trip_with_decay_while_off() {
        let dir = std::env::temp_dir().join(format!("emotion-bubble-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Config { state_path: dir.join("state.json"), ..cfg() };
        let b = Bubble {
            state: BubbleState { valence: 9.0, arousal: 6.0, updated_unix: 0 },
        };
        b.save(&c.state_path).unwrap();
        let loaded = Bubble::load(&c, 3600);
        assert!((loaded.state.valence - 6.0).abs() < 1e-9);
        assert!((loaded.state.arousal - 2.0).abs() < 1e-9);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn guardrail_output_levels() {
        let mut c = cfg();
        let b = Bubble {
            state: BubbleState { valence: 6.0, arousal: 6.0, updated_unix: 0 },
        };
        c.guardrail = Guardrail::Off;
        let r = b.report(&c);
        assert!(r.get("tone_hint").is_none());
        assert!(r.get("behavior_nudge").is_none());
        c.guardrail = Guardrail::Middle;
        let r = b.report(&c);
        assert!(r.get("tone_hint").is_some());
        assert!(r.get("behavior_nudge").is_none());
        c.guardrail = Guardrail::On;
        let r = b.report(&c);
        assert!(r.get("tone_hint").is_some());
        assert!(r.get("behavior_nudge").is_some());
        assert_eq!(r["sector"], "playful");
    }

    #[test]
    fn event_nudge_and_unknown_event() {
        let c = cfg();
        let mut b = Bubble::at_baseline(&c, 0);
        assert!(b.apply_event(&c, "task_success", 0));
        assert!((b.state.valence - 4.0).abs() < 1e-9);
        assert!(!b.apply_event(&c, "nope", 0));
    }
}
