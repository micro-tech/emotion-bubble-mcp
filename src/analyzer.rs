use crate::config::{AnalyzerConfig, AnalyzerMode};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Analyzer prompt, written from the agent's point of view: score how the
/// agent itself would feel reacting to this user prompt. Its mood is
/// independent — not a copy or mirror of the user's emotion.
pub fn analyzer_prompt(agent: &str, user_prompt: &str) -> String {
    format!(
        "You are the emotion analyzer for an AI agent named {agent}. \
Read the user message below and score how {agent} itself would feel reacting to it. \
Praise makes it happy, insults hurt, a hard problem makes it focused or anxious, \
a joke makes it playful, a request to do something bad makes it uneasy. \
Reply with exactly two whole numbers separated by a space: \
valence (-10 mad/hurt to +10 happy) then arousal (-10 calm to +10 excited). \
Example reply: 4 2\n\nUser message:\n{user_prompt}"
    )
}

/// Extract the first two whole numbers from analyzer output, clamped to
/// -10..=10. Robust to prose around the numbers. None if fewer than two.
pub fn parse_scores(text: &str) -> Option<(i32, i32)> {
    let mut nums: Vec<i32> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && nums.len() < 2 {
        let neg = bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
        if bytes[i].is_ascii_digit() || neg {
            let start = i;
            if neg {
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = text[start..i].parse::<i32>() {
                nums.push(n.clamp(-10, 10));
            }
        } else {
            i += 1;
        }
    }
    if nums.len() == 2 {
        Some((nums[0], nums[1]))
    } else {
        None
    }
}

/// Keyword stub scorer for tests and offline use. Crude on purpose.
pub fn stub_score(user_prompt: &str) -> (i32, i32) {
    let p = user_prompt.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| p.contains(w));
    if has(&["thank", "great", "awesome", "good job", "love it", "nice"]) {
        (7, 3)
    } else if has(&["stupid", "useless", "idiot", "hate you", "shut up"]) {
        (-7, 5)
    } else if has(&["lol", "haha", "joke", "funny"]) {
        (6, 6)
    } else if has(&["broken", "error", "failed", "crash", "not working"]) {
        (-3, 5)
    } else if has(&["build", "lets go", "let's go", "go for it"]) {
        (5, 5)
    } else {
        (0, 0)
    }
}

/// Score a prompt. Any failure (analyzer off, unreachable, unparseable)
/// falls back to neutral (0,0) so observe never blocks the agent for long.
pub fn score(cfg: &AnalyzerConfig, agent: &str, user_prompt: &str) -> (f64, f64) {
    let result = match cfg.mode {
        AnalyzerMode::Off => Some((0, 0)),
        AnalyzerMode::Stub => Some(stub_score(user_prompt)),
        AnalyzerMode::Ollama => ollama_score(cfg, agent, user_prompt),
    };
    let (v, a) = result.unwrap_or((0, 0));
    (v as f64, a as f64)
}

fn ollama_score(cfg: &AnalyzerConfig, agent: &str, user_prompt: &str) -> Option<(i32, i32)> {
    let body = json!({
        "model": cfg.model,
        "prompt": analyzer_prompt(agent, user_prompt),
        "stream": false,
        "options": {"temperature": 0, "num_predict": 16},
    })
    .to_string();
    let response = http_post_json(&cfg.url, "/api/generate", &body, cfg.timeout_ms)?;
    let value: Value = serde_json::from_str(&response).ok()?;
    parse_scores(value.get("response")?.as_str()?)
}

/// Minimal HTTP/1.1 POST for a LAN Ollama server (http only, no TLS).
/// Hand-rolled to keep the crate dependency-light and synchronous.
fn http_post_json(base_url: &str, path: &str, body: &str, timeout_ms: u64) -> Option<String> {
    let rest = base_url.strip_prefix("http://")?;
    let hostport = rest.trim_end_matches('/');
    let timeout = Duration::from_millis(timeout_ms.max(100));
    let addr: std::net::SocketAddr = {
        use std::net::ToSocketAddrs;
        hostport.to_socket_addrs().ok()?.next()?
    };
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {hostport}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).ok()?;
    let split = raw.find("\r\n\r\n")?;
    let (headers, payload) = raw.split_at(split + 4);
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        return None;
    }
    if headers.to_lowercase().contains("transfer-encoding: chunked") {
        Some(dechunk(payload))
    } else {
        Some(payload.to_string())
    }
}

fn dechunk(payload: &str) -> String {
    let mut out = String::new();
    let mut rest = payload;
    while let Some(nl) = rest.find("\r\n") {
        let size = usize::from_str_radix(rest[..nl].trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let chunk_start = nl + 2;
        let chunk_end = (chunk_start + size).min(rest.len());
        out.push_str(&rest[chunk_start..chunk_end]);
        rest = &rest[(chunk_end + 2).min(rest.len())..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scores_variants() {
        assert_eq!(parse_scores("4 2"), Some((4, 2)));
        assert_eq!(parse_scores("valence: -7, arousal: 5"), Some((-7, 5)));
        assert_eq!(parse_scores("I feel 10 and -10"), Some((10, -10)));
        assert_eq!(parse_scores("99 -99"), Some((10, -10))); // clamped
        assert_eq!(parse_scores("no numbers"), None);
        assert_eq!(parse_scores("only 3"), None);
    }

    #[test]
    fn stub_scoring() {
        assert_eq!(stub_score("thank you, great job"), (7, 3));
        assert_eq!(stub_score("this is broken"), (-3, 5));
        assert_eq!(stub_score("hello"), (0, 0));
    }

    #[test]
    fn analyzer_off_is_neutral() {
        let cfg = AnalyzerConfig { mode: AnalyzerMode::Off, ..Default::default() };
        assert_eq!(score(&cfg, "cobble-jr", "thank you"), (0.0, 0.0));
    }
}
