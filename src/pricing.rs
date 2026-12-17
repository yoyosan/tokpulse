use crate::model::ProviderId;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

#[derive(Debug, Clone)]
pub struct PricingRule {
    pub pattern: String,
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_read: f64,
}

static OVERRIDES: OnceLock<RwLock<Vec<PricingRule>>> = OnceLock::new();

pub fn pricing_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse")
        .join("pricing.toml")
}

pub fn ensure_starter_pricing_file() -> PathBuf {
    let p = pricing_path();
    if !p.exists() {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let starter = r#"# TokPulse Custom Model Pricing Overrides
# Format: "model-pattern" = [input_per_1m, output_per_1m, cache_write_per_1m, cache_read_per_1m]
# Supports trailing wildcard `*` (case-insensitive). Example entries:
#
# "deepseek-chat" = [0.28, 0.42, 0.28, 0.028]
# "deepseek-reasoner" = [0.55, 2.19, 0.55, 0.14]
# "ollama/*" = [0.0, 0.0, 0.0, 0.0]
# "vllm/*" = [0.0, 0.0, 0.0, 0.0]
"#;
        let _ = std::fs::write(&p, starter);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
    }
    p
}

fn parse_pricing_toml(text: &str) -> Result<Vec<PricingRule>, String> {
    let mut rules = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected `pattern = [...]`"));
        };
        let pattern = k.trim().trim_matches('"').trim_matches('\'').to_lowercase();
        let trimmed_v = v.trim();
        if !trimmed_v.starts_with('[') || !trimmed_v.ends_with(']') {
            return Err(format!(
                "line {line_no}: expected bracketed rate array `[...]`"
            ));
        }
        let vals_str = &trimmed_v[1..trimmed_v.len() - 1];
        let mut nums = Vec::new();
        for part in vals_str.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            let val = p
                .parse::<f64>()
                .map_err(|_| format!("line {line_no}: invalid number `{p}`"))?;
            if !val.is_finite() || val < 0.0 {
                return Err(format!(
                    "line {line_no}: rate `{p}` must be finite and non-negative"
                ));
            }
            nums.push(val);
        }
        if pattern.is_empty() || nums.len() < 2 || nums.len() > 4 {
            return Err(format!(
                "line {line_no}: expected non-empty pattern and 2..=4 rates"
            ));
        }
        let input = nums[0];
        let output = nums[1];
        let cache_write = *nums.get(2).unwrap_or(&input);
        let cache_read = *nums.get(3).unwrap_or(&(input * 0.1));
        rules.push(PricingRule {
            pattern,
            input,
            output,
            cache_write,
            cache_read,
        });
    }
    Ok(rules)
}

pub fn reload_pricing_overrides() -> Result<usize, String> {
    let text = match std::fs::read_to_string(pricing_path()) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("read pricing.toml: {e}")),
    };
    let rules = parse_pricing_toml(&text)?;
    let count = rules.len();
    let lock = OVERRIDES.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut w) = lock.write() {
        *w = rules;
    }
    Ok(count)
}

pub fn lookup_pricing(provider: ProviderId, model: &str) -> (f64, f64, f64, f64) {
    let lock = OVERRIDES.get_or_init(|| {
        let rules = std::fs::read_to_string(pricing_path())
            .ok()
            .and_then(|s| parse_pricing_toml(&s).ok())
            .unwrap_or_default();
        RwLock::new(rules)
    });
    let ml = model.to_lowercase();
    if let Ok(rules) = lock.read() {
        for r in rules.iter() {
            let matched = if let Some(pfx) = r.pattern.strip_suffix('*') {
                ml.starts_with(pfx)
            } else {
                ml == r.pattern || ml.contains(&r.pattern)
            };
            if matched {
                return (r.input, r.output, r.cache_write, r.cache_read);
            }
        }
    }
    provider.default_pricing(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_pricing_rules() {
        let rules = parse_pricing_toml(
            r#"
            # comment
            "ollama/*" = [0.0, 0.0, 0.0, 0.0]
            "deepseek-chat" = [0.28, 0.42, 0.28, 0.028]
            "#,
        )
        .unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].pattern, "ollama/*");
        assert!((rules[1].cache_read - 0.028).abs() < 1e-6);

        // Rejects invalid / negative / NaN rates instead of silently shifting columns
        assert!(parse_pricing_toml(r#""bad" = [1.0, nope, 2.0]"#).is_err());
        assert!(parse_pricing_toml(r#""neg" = [-1.0, 2.0]"#).is_err());
        assert!(parse_pricing_toml(r#""nan" = [NaN, 2.0]"#).is_err());
    }
}
