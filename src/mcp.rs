use crate::analyzer;
use crate::bubble::{now_unix, Bubble};
use crate::config::Config;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub struct Server {
    cfg: Config,
    bubble: Bubble,
}

impl Server {
    pub fn new(cfg: Config) -> Self {
        let bubble = Bubble::load(&cfg, now_unix());
        Self { cfg, bubble }
    }

    fn persist(&self) {
        if let Err(e) = self.bubble.save(&self.cfg.state_path) {
            eprintln!("emotion-bubble-mcp: state save failed: {e}");
        }
    }

    pub fn state_report(&mut self) -> Value {
        self.bubble.decay(&self.cfg, now_unix());
        self.bubble.report(&self.cfg)
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "emotion_observe" => {
                let prompt = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .ok_or("emotion_observe requires string arg: prompt")?;
                // Optional explicit score override (tests / manual scoring).
                let (v, a) = match (args.get("valence"), args.get("arousal")) {
                    (Some(v), Some(a)) => (
                        v.as_f64().ok_or("valence must be a number")?,
                        a.as_f64().ok_or("arousal must be a number")?,
                    ),
                    _ => analyzer::score(&self.cfg.analyzer, &self.cfg.agent, prompt),
                };
                self.bubble.drift_toward(&self.cfg, v, a, now_unix());
                self.persist();
                let mut report = self.bubble.report(&self.cfg);
                report["analyzer_point"] = json!([v, a]);
                Ok(report)
            }
            "emotion_state" => Ok(self.state_report()),
            "emotion_reset" => {
                self.bubble.reset(&self.cfg, now_unix());
                self.persist();
                Ok(self.bubble.report(&self.cfg))
            }
            "emotion_event" => {
                let kind = args
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .ok_or("emotion_event requires string arg: kind")?;
                let applied = self.bubble.apply_event(&self.cfg, kind, now_unix());
                if applied {
                    self.persist();
                }
                let mut report = self.bubble.report(&self.cfg);
                report["event"] = json!(kind);
                report["applied"] = json!(applied);
                Ok(report)
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }

    /// Handle one JSON-RPC message. Returns None for notifications.
    pub fn handle(&mut self, msg: &Value) -> Option<Value> {
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
        // Notifications (e.g. notifications/initialized) have no id: no reply.
        let id = msg.get("id").cloned()?;
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "emotion-bubble-mcp", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_definitions()})),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match self.call_tool(name, &args) {
                    Ok(report) => Ok(json!({
                        "content": [{"type": "text", "text": report.to_string()}],
                        "structuredContent": report,
                        "isError": false,
                    })),
                    Err(e) => Ok(json!({
                        "content": [{"type": "text", "text": e}],
                        "isError": true,
                    })),
                }
            }
            other => Err((-32601, format!("method not found: {other}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        })
    }

    pub fn serve_stdio(&mut self) -> Result<(), String> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for line in stdin.lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(e) => {
                    let err = json!({"jsonrpc":"2.0","id":null,
                        "error":{"code":-32700,"message":format!("parse error: {e}")}});
                    writeln!(out, "{err}").map_err(|e| e.to_string())?;
                    out.flush().map_err(|e| e.to_string())?;
                    continue;
                }
            };
            if let Some(response) = self.handle(&msg) {
                writeln!(out, "{response}").map_err(|e| e.to_string())?;
                out.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "emotion_observe",
            "description": "Give the plugin a copy of the user prompt. The analyzer scores how the agent itself would feel reacting to it, and the emotional bubble drifts toward that point. Returns the new state. Optional valence/arousal args override the analyzer (tests/manual).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "valence": {"type": "number", "minimum": -10, "maximum": 10},
                    "arousal": {"type": "number", "minimum": -10, "maximum": 10}
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "emotion_state",
            "description": "Current bubble state: valence, arousal, sector, and tone hint / behavior nudge per guardrail config. Mood colors tone only, never task logic.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "emotion_reset",
            "description": "Reset the bubble to the agent temperament baseline.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "emotion_event",
            "description": "Apply an event nudge from config (task_success, task_failure, error, praise, insult, idle, bad_task, good_task, or custom kinds from config).",
            "inputSchema": {
                "type": "object",
                "properties": {"kind": {"type": "string"}},
                "required": ["kind"]
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AnalyzerMode;

    fn test_server() -> Server {
        let cfg = Config {
            state_path: std::env::temp_dir()
                .join(format!("emotion-bubble-mcp-test-{}.json", std::process::id())),
            analyzer: crate::config::AnalyzerConfig {
                mode: AnalyzerMode::Stub,
                ..Default::default()
            },
            ..Config::default()
        };
        Server::new(cfg)
    }

    fn call(server: &mut Server, name: &str, args: Value) -> Value {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":args}});
        let resp = server.handle(&msg).unwrap();
        resp["result"]["structuredContent"].clone()
    }

    #[test]
    fn mcp_initialize_and_tools_list() {
        let mut s = test_server();
        let resp = s
            .handle(&json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}))
            .unwrap();
        assert_eq!(resp["result"]["serverInfo"]["name"], "emotion-bubble-mcp");
        let resp = s
            .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
            .unwrap();
        assert_eq!(resp["result"]["tools"].as_array().unwrap().len(), 4);
        // Notification: no response.
        assert!(s
            .handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .is_none());
    }

    #[test]
    fn observe_state_reset_event_flow() {
        let mut s = test_server();
        let r = call(&mut s, "emotion_reset", json!({}));
        assert_eq!(r["valence"], 3.0);
        let r = call(&mut s, "emotion_observe", json!({"prompt": "thank you, great job"}));
        assert_eq!(r["analyzer_point"], json!([7.0, 3.0]));
        assert!(r["valence"].as_f64().unwrap() > 3.0);
        let r = call(&mut s, "emotion_event", json!({"kind": "task_failure"}));
        assert_eq!(r["applied"], true);
        let r = call(&mut s, "emotion_state", json!({}));
        assert!(r.get("sector").is_some());
    }
}
