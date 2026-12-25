//! Live telemetry state and tolerant parsers for local Pyroclast / Muse Glimmer (`:11437`).
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Snapshot of the local Pyroclast / Muse Glimmer server (`http://127.0.0.1:11437`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MuseStatus {
    pub online: bool,
    pub game_mode: bool,
    pub model: String,
    pub backend: String,
    pub mode: String,
    pub phase: String,
    pub generating: bool,
    pub active_requests: u32,
    pub queued: u32,
    pub tok_per_sec: f32,
    pub prompt_tok_per_sec: f32,
    pub kv_cache_hit_pct: Option<f32>,
    pub total_requests: u64,
    pub tool_calls: u64,
    pub last_prompt_tokens: u64,
    pub last_generated_tokens: u64,
    pub last_updated: i64,
}

impl MuseStatus {
    /// Short pill label when generating or showing in the AI island.
    pub fn short_label(&self) -> String {
        if self.game_mode {
            return "Muse: Game Mode".into();
        }
        if !self.online {
            return "Muse: Offline".into();
        }
        if self.generating {
            if self.tok_per_sec > 0.5 {
                return format!("Muse {:.0} t/s", self.tok_per_sec);
            }
            if !self.phase.is_empty() && self.phase != "idle" {
                return format!("Muse {}", self.phase);
            }
            return "Muse generating".into();
        }
        if self.tok_per_sec > 0.5 {
            format!("Muse {:.0} t/s", self.tok_per_sec)
        } else {
            "Muse ready".into()
        }
    }
}

fn str_field(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    None
}

fn u64_field(v: &Value, keys: &[&str]) -> Option<u64> {
    for k in keys {
        if let Some(n) = v.get(*k).and_then(Value::as_u64) {
            return Some(n);
        }
        if let Some(f) = v.get(*k).and_then(Value::as_f64).filter(|f| *f >= 0.0 && f.is_finite()) {
            return Some(f.round() as u64);
        }
    }
    None
}

fn f32_field(v: &Value, keys: &[&str]) -> Option<f32> {
    for k in keys {
        if let Some(f) = v.get(*k).and_then(Value::as_f64).filter(|f| f.is_finite()) {
            return Some(f as f32);
        }
    }
    None
}

/// Merge a `/status` JSON response (Pyroclast native or `muse_gateway.py` compatible).
pub fn merge_status(st: &mut MuseStatus, json: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return false };
    st.online = true;
    if let Some(gm) = v.get("game_mode").and_then(Value::as_bool) {
        st.game_mode |= gm;
    }
    if let Some(phase) = str_field(&v, &["phase", "status", "state"]) {
        if phase == "game_mode" {
            st.game_mode = true;
        }
        st.phase = phase;
    }
    if let Some(busy) = v.get("busy").and_then(Value::as_bool) {
        st.generating = busy;
    } else if matches!(st.phase.as_str(), "decode" | "prefill" | "generating" | "busy") {
        st.generating = true;
    }
    if let Some(q) = u64_field(&v, &["queued", "queue_depth"]) {
        st.queued = q as u32;
    }
    if let Some(a) = u64_field(&v, &["active_requests", "active"]) {
        st.active_requests = a as u32;
        if a > 0 {
            st.generating = true;
        }
    }
    if let Some(m) = str_field(&v, &["model", "model_id", "primary_model"]) {
        st.model = m;
    }
    if let Some(b) = str_field(&v, &["backend", "active_backend", "engine"]) {
        st.backend = b;
    }
    if let Some(t) = f32_field(&v, &["tok_per_sec", "decode_tps", "gen_tps", "tokens_per_second"]) {
        st.tok_per_sec = t;
    }
    if let Some(t) = f32_field(&v, &["prompt_tok_per_sec", "prefill_tps", "prompt_tps"]) {
        st.prompt_tok_per_sec = t;
    }
    if let Some(p) = u64_field(&v, &["prompt_tokens", "last_prompt_tokens"]) {
        st.last_prompt_tokens = p;
    }
    if let Some(g) = u64_field(&v, &["generated", "generated_tokens", "last_generated_tokens"]) {
        st.last_generated_tokens = g;
    }
    if let Some(kv) = f32_field(&v, &["kv_cache_hit_pct", "prefix_hit_pct", "cache_hit_pct"]) {
        st.kv_cache_hit_pct = Some(kv.clamp(0.0, 100.0));
    }
    true
}

/// Merge a `/gateway/status` JSON response from `muse_gateway.py`.
pub fn merge_gateway_status(st: &mut MuseStatus, json: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return false };
    st.online = true;
    if let Some(gm) = v.get("game_mode").and_then(Value::as_bool) {
        st.game_mode |= gm;
    }
    if let Some(b) = str_field(&v, &["active_backend", "backend"]) {
        st.backend = b;
    }
    if let Some(m) = str_field(&v, &["active_mode", "mode"]) {
        st.mode = m;
    }
    if let Some(m) = str_field(&v, &["primary_model", "model"]) {
        st.model = m;
    }
    if let Some(stats) = v.get("stats") {
        if let Some(a) = u64_field(stats, &["active_requests"]) {
            st.active_requests = a as u32;
            st.generating |= a > 0;
        }
        if let Some(d) = u64_field(stats, &["decoding_requests"]) {
            if d > 0 {
                st.generating = true;
            }
        }
        if let Some(r) = u64_field(stats, &["requests", "total_requests", "chat_requests"]) {
            st.total_requests = st.total_requests.max(r);
        }
        if let Some(tc) = u64_field(stats, &["tool_calls", "tool_calls_repaired", "shield_recoveries"]) {
            st.tool_calls = st.tool_calls.max(tc);
        }
        if let Some(t) = f32_field(stats, &["last_tok_per_sec", "avg_tok_per_sec", "tok_per_sec", "decode_tps"]) {
            if t > 0.0 {
                st.tok_per_sec = t;
            }
        }
        if let Some(p) = u64_field(stats, &["last_prompt_tokens"]) {
            st.last_prompt_tokens = p;
        }
        if let Some(g) = u64_field(stats, &["last_generated_tokens"]) {
            st.last_generated_tokens = g;
        }
    }
    true
}

/// Merge Prometheus-style `/metrics` text from Pyroclast (`pyroclast_*` / `llamacpp:*`).
pub fn merge_metrics_text(st: &mut MuseStatus, text: &str) -> bool {
    let mut any = false;
    let mut prefix_hits = None::<f64>;
    let mut prefix_total = None::<f64>;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(name), Some(val_str)) = (parts.next(), parts.next()) else { continue };
        let Ok(val) = val_str.parse::<f64>() else { continue };
        if !val.is_finite() {
            continue;
        }
        let base = name.split('{').next().unwrap_or(name);
        match base {
            "pyroclast_decode_tokens_per_second" | "pyroclast_tokens_per_second" | "llamacpp:predicted_tokens_seconds" => {
                if val > 0.0 {
                    st.tok_per_sec = val as f32;
                }
                any = true;
            }
            "pyroclast_prefill_tokens_per_second" | "llamacpp:prompt_tokens_seconds" => {
                if val > 0.0 {
                    st.prompt_tok_per_sec = val as f32;
                }
                any = true;
            }
            "pyroclast_requests_total" | "llamacpp:requests_total" => {
                st.total_requests = st.total_requests.max(val.max(0.0).round() as u64);
                any = true;
            }
            "pyroclast_tool_calls_total" | "pyroclast_tool_calls_parsed_total" => {
                st.tool_calls = st.tool_calls.max(val.max(0.0).round() as u64);
                any = true;
            }
            "pyroclast_kv_cache_hit_ratio" | "pyroclast_prefix_cache_hit_ratio" => {
                let pct = if val <= 1.0 { val * 100.0 } else { val };
                st.kv_cache_hit_pct = Some((pct as f32).clamp(0.0, 100.0));
                any = true;
            }
            "pyroclast_prefix_cache_hits_total" | "pyroclast_kv_prefix_hits_total" => {
                prefix_hits = Some(val);
                any = true;
            }
            "pyroclast_prefix_cache_lookups_total" | "pyroclast_kv_prefix_lookups_total" => {
                prefix_total = Some(val);
                any = true;
            }
            "pyroclast_requests_active" | "llamacpp:requests_processing" => {
                let active = val.max(0.0).round() as u32;
                st.active_requests = st.active_requests.max(active);
                if active > 0 {
                    st.generating = true;
                }
                any = true;
            }
            _ => {}
        }
    }
    if st.kv_cache_hit_pct.is_none() {
        if let (Some(h), Some(t)) = (prefix_hits, prefix_total) {
            if t > 0.0 {
                st.kv_cache_hit_pct = Some(((h / t) * 100.0).clamp(0.0, 100.0) as f32);
            }
        }
    }
    any
}

/// Verify a configured URL is strictly loopback (`http://127.0.0.1:...` or `http://localhost:...`).
pub fn is_loopback_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let host = rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_and_gateway_and_metrics() {
        let mut st = MuseStatus::default();
        assert!(merge_status(
            &mut st,
            r#"{"busy":true,"queued":1,"phase":"decode","prompt_tokens":1420,"generated":312,"model":"Muse-Glimmer-1.5-30B-Heretic-Q4_K","backend":"pyroclast","game_mode":false}"#
        ));
        assert!(st.online && st.generating && !st.game_mode);
        assert_eq!(st.phase, "decode");
        assert_eq!(st.queued, 1);
        assert_eq!(st.model, "Muse-Glimmer-1.5-30B-Heretic-Q4_K");
        assert_eq!(st.backend, "pyroclast");

        assert!(merge_gateway_status(
            &mut st,
            r#"{"active_backend":"pyroclast","active_mode":"balanced","game_mode":false,"stats":{"requests":42,"tool_calls":19,"active_requests":1,"last_tok_per_sec":218.4}}"#
        ));
        assert_eq!(st.mode, "balanced");
        assert_eq!(st.total_requests, 42);
        assert_eq!(st.tool_calls, 19);
        assert!((st.tok_per_sec - 218.4).abs() < 0.1);
        assert_eq!(st.short_label(), "Muse 218 t/s");

        let mut st2 = MuseStatus::default();
        assert!(merge_metrics_text(
            &mut st2,
            "# HELP pyroclast_decode_tokens_per_second speed\npyroclast_decode_tokens_per_second 245.5\npyroclast_kv_cache_hit_ratio 0.87\npyroclast_tool_calls_total 12\n"
        ));
        assert!((st2.tok_per_sec - 245.5).abs() < 0.1);
        assert_eq!(st2.kv_cache_hit_pct, Some(87.0));
        assert_eq!(st2.tool_calls, 12);
    }

    #[test]
    fn loopback_url_check_blocks_remote_hosts() {
        assert!(is_loopback_url("http://127.0.0.1:11437"));
        assert!(is_loopback_url("http://localhost:11437/status"));
        assert!(!is_loopback_url("http://192.168.1.5:11437"));
        assert!(!is_loopback_url("https://example.com"));
    }
}
