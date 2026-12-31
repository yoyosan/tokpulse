use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Claude,
    Gemini,
    Codex,
    DeepSeek,
    Kimi,
    ZCode,
    OpenCode,
}

impl ProviderId {
    pub const ALL: [ProviderId; 7] = [
        ProviderId::Claude,
        ProviderId::Gemini,
        ProviderId::Codex,
        ProviderId::DeepSeek,
        ProviderId::Kimi,
        ProviderId::ZCode,
        ProviderId::OpenCode,
    ];

    pub fn slug(&self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Codex => "codex",
            Self::DeepSeek => "deepseek",
            Self::Kimi => "kimi",
            Self::ZCode => "zcode",
            Self::OpenCode => "opencode",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(Self::Claude),
            "gemini" => Some(Self::Gemini),
            "codex" => Some(Self::Codex),
            "deepseek" => Some(Self::DeepSeek),
            "kimi" => Some(Self::Kimi),
            "zcode" => Some(Self::ZCode),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini (Antigravity)",
            Self::Codex => "Codex / ChatGPT",
            Self::DeepSeek => "DeepSeek",
            Self::Kimi => "Kimi Code",
            Self::ZCode => "ZCode / GLM",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            Self::Claude => "✽",
            Self::Gemini => "✦",
            Self::Codex => "⬢",
            Self::DeepSeek => "D",
            Self::Kimi => "K",
            Self::ZCode => "Z",
            Self::OpenCode => "O",
        }
    }

    pub fn accent(&self) -> &'static str {
        match self {
            Self::Claude => "#d97757",
            Self::Gemini => "#4e8cff",
            Self::Codex => "#10a37f",
            Self::DeepSeek => "#4d6bfe",
            Self::Kimi => "#3b82f6",
            Self::ZCode => "#6366f1",
            Self::OpenCode => "#0d9488",
        }
    }

    pub fn heat_hue(&self) -> u16 {
        match self {
            Self::Claude => 16,
            Self::Gemini => 218,
            Self::Codex => 163,
            Self::DeepSeek => 228,
            Self::Kimi => 217,
            Self::ZCode => 238,
            Self::OpenCode => 174,
        }
    }

    pub fn strip_prefix(&self) -> &'static str {
        match self {
            Self::Claude => "claude-",
            Self::Gemini => "gemini-",
            Self::Codex => "gpt-",
            Self::DeepSeek => "deepseek-",
            Self::Kimi => "kimi-code/",
            Self::ZCode => "glm-",
            Self::OpenCode => "",
        }
    }

    pub fn short_model(&self, m: &str) -> String {
        m.strip_prefix(self.strip_prefix()).unwrap_or(m).to_string()
    }

    pub fn context_window(&self, model: &str) -> u64 {
        let ml = model.to_lowercase();
        match self {
            Self::Gemini => 1_000_000,
            Self::Claude => {
                if ml.contains("1m") {
                    1_000_000
                } else {
                    200_000
                }
            }
            Self::Codex => {
                if ml.contains("astra") {
                    400_000
                } else {
                    272_000
                }
            }
            Self::DeepSeek => {
                if ml.contains("flash") || ml.contains("v4") {
                    1_000_000
                } else {
                    128_000
                }
            }
            Self::Kimi => 256_000,
            Self::ZCode => 200_000,
            Self::OpenCode => {
                if ml.contains("gemini") {
                    1_000_000
                } else if ml.contains("deepseek") {
                    if ml.contains("flash") || ml.contains("v4") {
                        1_000_000
                    } else {
                        128_000
                    }
                } else if ml.contains("astra") {
                    400_000
                } else if ml.contains("gpt-") {
                    272_000
                } else if ml.contains("kimi") {
                    256_000
                } else if ml.contains("1m") {
                    1_000_000
                } else {
                    200_000
                }
            }
        }
    }

    /// Context window accounting for observed prompt sizes (e.g. Claude 1M tier
    /// without `"1m"` in the model ID).
    pub fn effective_context_window(&self, model: &str, observed_prompt: u64) -> u64 {
        let base = self.context_window(model);
        if observed_prompt > base {
            1_000_000.max(observed_prompt)
        } else {
            base
        }
    }

    /// Approximate USD per 1M tokens (checking `~/.tokpulse/pricing.toml` overrides first):
    /// `(fresh_input, output, cache_write, cache_read)`
    pub fn pricing(&self, model: &str) -> (f64, f64, f64, f64) {
        crate::pricing::lookup_pricing(*self, model)
    }

    pub fn default_pricing(&self, model: &str) -> (f64, f64, f64, f64) {
        let ml = model.to_lowercase();
        if ml.contains("deepseek") {
            return if ml.contains("reasoner") || ml.contains("r1") {
                (0.55, 2.19, 0.55, 0.14)
            } else {
                (0.28, 0.42, 0.28, 0.028)
            };
        }
        match self {
            Self::Claude => {
                if ml.contains("fable") {
                    (10.0, 50.0, 12.50, 0.25)
                } else if ml.contains("opus-5-5") {
                    (4.0, 20.0, 5.0, 0.20)
                } else if ml.contains("sonnet-5-5") {
                    (2.0, 10.0, 2.50, 0.10)
                } else if ml.contains("sonnet") {
                    (2.0, 10.0, 2.50, 0.20)
                } else if ml.contains("haiku") {
                    (1.0, 5.0, 1.25, 0.10)
                } else {
                    (5.0, 25.0, 6.25, 0.50)
                }
            }
            Self::Gemini => {
                if ml.contains("hydrogen") {
                    (1.25, 10.0, 1.25, 0.125)
                } else if ml.contains("flash") {
                    (0.30, 2.50, 0.30, 0.03)
                } else {
                    (2.50, 15.0, 2.50, 0.25)
                }
            }
            Self::Codex => {
                if ml.contains("astra") {
                    (10.0, 50.0, 10.0, 1.0)
                } else if ml.contains("6.2-sol") {
                    (3.0, 15.0, 3.0, 0.30)
                } else {
                    (2.0, 10.0, 2.0, 0.15)
                }
            }
            Self::DeepSeek => (0.28, 0.42, 0.28, 0.028),
            Self::Kimi => (0.60, 2.50, 0.60, 0.15),
            Self::ZCode => {
                if ml.contains("flash") {
                    (0.15, 0.50, 0.15, 0.03)
                } else {
                    (1.40, 4.40, 1.40, 0.26)
                }
            }
            Self::OpenCode => {
                if ml.contains("claude")
                    || ml.contains("opus")
                    || ml.contains("sonnet")
                    || ml.contains("haiku")
                    || ml.contains("fable")
                {
                    Self::Claude.default_pricing(model)
                } else if ml.contains("gpt")
                    || ml.contains("astra")
                    || ml.contains("sol")
                    || ml.contains("codex")
                {
                    Self::Codex.default_pricing(model)
                } else if ml.contains("gemini") || ml.contains("hydrogen") {
                    Self::Gemini.default_pricing(model)
                } else if ml.contains("kimi") {
                    Self::Kimi.default_pricing(model)
                } else if ml.contains("glm") {
                    Self::ZCode.default_pricing(model)
                } else {
                    (1.0, 4.0, 1.0, 0.10)
                }
            }
        }
    }
}

/// Normalized per-request record emitted by every ProviderAdapter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    pub provider: ProviderId,
    pub start: f64,
    pub end: f64,
    /// Optional timestamp of first streamed block / TTFT boundary.
    pub first_block: Option<f64>,
    pub output_tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub thinking_tokens: u64,
    pub text_chars: u64,
    pub model: String,
    pub session_id: String,
    /// Stable per-request identifier from the provider log (empty falls back to rounded `start`).
    #[serde(default)]
    pub request_id: String,
    pub project: String,
    pub is_subagent: bool,
    /// Local tool execution time preceding this request (seconds).
    pub tool_exec_sec: f64,
    /// Harness glue/hook/compaction time preceding this request (seconds).
    pub harness_sec: f64,
    /// Names of tools executed during `tool_exec_sec`.
    pub prev_tools: Vec<String>,
}

impl RequestRecord {
    pub fn dur(&self) -> f64 {
        self.end - self.start
    }

    pub fn stable_request_id(&self) -> String {
        if !self.request_id.is_empty() {
            self.request_id.clone()
        } else {
            let start_ms = (self.start * 1000.0).round() as i64;
            format!("ts:{start_ms}")
        }
    }

    pub fn prompt_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn uncached_prompt_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.cache_write_tokens)
    }

    pub fn total_gap(&self) -> f64 {
        self.tool_exec_sec + self.harness_sec
    }

    pub fn active_sec(&self) -> f64 {
        self.dur().max(0.0) + self.total_gap()
    }

    pub fn ttft(&self) -> Option<f64> {
        let t0 = self.first_block?;
        if t0 >= self.start && t0 <= self.end + 0.05 {
            let dt = t0 - self.start;
            if (0.05..=300.0).contains(&dt) {
                return Some(dt);
            }
        }
        None
    }

    pub fn prompt_tps(&self) -> Option<f64> {
        let tt = self.ttft()?;
        let pt = self.prompt_tokens();
        if pt < 100 {
            return None;
        }
        let v = pt as f64 / tt;
        if v <= 2_000_000.0 {
            Some(v)
        } else {
            None
        }
    }

    pub fn prefill_tps(&self) -> Option<f64> {
        let tt = self.ttft()?;
        let up = self.uncached_prompt_tokens();
        if up < 500 {
            return None;
        }
        let v = up as f64 / tt;
        if v <= 500_000.0 {
            Some(v)
        } else {
            None
        }
    }

    pub fn prompt_rate(&self) -> Option<f64> {
        let d = self.dur();
        let pt = self.prompt_tokens();
        if d < 0.3 || pt < 100 {
            return None;
        }
        let v = pt as f64 / d;
        if v <= 2_000_000.0 {
            Some(v)
        } else {
            None
        }
    }

    pub fn cost_usd(&self) -> f64 {
        let (ri, ro, rcw, rcr) = self.provider.pricing(&self.model);
        (self.input_tokens as f64 * ri
            + self.cache_write_tokens as f64 * rcw
            + self.cache_read_tokens as f64 * rcr
            + self.output_tokens as f64 * ro)
            / 1e6
    }

    pub fn cache_saved_usd(&self) -> f64 {
        let (ri, _, _, rcr) = self.provider.pricing(&self.model);
        self.cache_read_tokens as f64 * (ri - rcr).max(0.0) / 1e6
    }

    pub fn is_clean_speed(&self) -> bool {
        let d = self.dur();
        if !(0.3..=900.0).contains(&d) || self.output_tokens < 20 {
            return false;
        }
        (self.output_tokens as f64 / d) <= 600.0
    }

    pub fn tps(&self) -> Option<f64> {
        if self.is_clean_speed() {
            Some(self.output_tokens as f64 / self.dur())
        } else {
            None
        }
    }

    /// Pure output decode speed excluding TTFT / prompt-processing time.
    pub fn decode_tps(&self) -> Option<f64> {
        let tt = self.ttft()?;
        let dec_sec = self.dur() - tt;
        if dec_sec < 0.2 || self.output_tokens < 20 {
            return None;
        }
        let v = self.output_tokens as f64 / dec_sec;
        if v <= 800.0 {
            Some(v)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Diagnosis {
    pub badge: &'static str,
    pub category: &'static str,
    pub headline: String,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rec() -> RequestRecord {
        RequestRecord {
            provider: ProviderId::Claude,
            start: 100.0,
            end: 110.0,
            first_block: Some(102.0),
            output_tokens: 800,
            input_tokens: 2_000,
            cache_read_tokens: 48_000,
            cache_write_tokens: 1_000,
            thinking_tokens: 100,
            text_chars: 2_400,
            model: "claude-opus-5-5".to_string(),
            session_id: "sess1".to_string(),
            request_id: "req-1".to_string(),
            project: "demo".to_string(),
            is_subagent: false,
            tool_exec_sec: 2.0,
            harness_sec: 0.5,
            prev_tools: vec!["Bash".to_string()],
        }
    }

    #[test]
    fn computes_prompt_decode_and_tps_metrics() {
        let r = sample_rec();
        assert!((r.dur() - 10.0).abs() < 1e-6);
        assert_eq!(r.prompt_tokens(), 51_000);
        assert_eq!(r.uncached_prompt_tokens(), 3_000);
        assert!((r.ttft().unwrap() - 2.0).abs() < 1e-6);
        assert!((r.tps().unwrap() - 80.0).abs() < 1e-6);
        // Pure decode: 800 tokens in (10 - 2) = 8s -> 100 tok/s
        assert!((r.decode_tps().unwrap() - 100.0).abs() < 1e-6);
        assert!((r.prompt_tps().unwrap() - 25_500.0).abs() < 1e-6);
        assert!((r.prefill_tps().unwrap() - 1_500.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_outlier_and_tiny_requests_for_tps() {
        let mut tiny = sample_rec();
        tiny.output_tokens = 10;
        assert!(tiny.tps().is_none());

        let mut fast = sample_rec();
        fast.end = 100.5;
        fast.output_tokens = 500; // 1000 tok/s > 600 cap
        assert!(fast.tps().is_none());
    }

    #[test]
    fn computes_cost_and_kv_cache_savings() {
        let r = sample_rec();
        // claude-opus-5-5: (4.0, 20.0, 5.0, 0.20) per 1M
        let expected_cost = (2_000.0 * 4.0 + 1_000.0 * 5.0 + 48_000.0 * 0.20 + 800.0 * 20.0) / 1e6;
        let expected_saved = 48_000.0 * (4.0 - 0.20) / 1e6;
        assert!((r.cost_usd() - expected_cost).abs() < 1e-9);
        assert!((r.cache_saved_usd() - expected_saved).abs() < 1e-9);
    }

    #[test]
    fn deepseek_pricing_applies_across_any_provider() {
        let (ri, ro, _, rcr) = ProviderId::Claude.default_pricing("deepseek-chat");
        assert!((ri - 0.28).abs() < 1e-6);
        assert!((ro - 0.42).abs() < 1e-6);
        assert!((rcr - 0.028).abs() < 1e-6);
    }
}
