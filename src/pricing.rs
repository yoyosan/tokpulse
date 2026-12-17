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

fn parse_pricing_toml(text: &str) -> Vec<PricingRule> {
    let mut rules = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let pattern = k.trim().trim_matches('"').trim_matches('\'').to_lowercase();
        let vals_str = v.trim().trim_start_matches('[').trim_end_matches(']');
        let nums: Vec<f64> = vals_str
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .collect();
        if !pattern.is_empty() && nums.len() >= 2 {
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
    }
    rules
}

pub fn reload_pricing_overrides() {
    let rules = std::fs::read_to_string(pricing_path())
        .map(|s| parse_pricing_toml(&s))
        .unwrap_or_default();
    let lock = OVERRIDES.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut w) = lock.write() {
        *w = rules;
    }
}

pub fn lookup_pricing(provider: ProviderId, model: &str) -> (f64, f64, f64, f64) {
    let lock = OVERRIDES.get_or_init(|| {
        let rules = std::fs::read_to_string(pricing_path())
            .map(|s| parse_pricing_toml(&s))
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
        );
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].pattern, "ollama/*");
        assert!((rules[1].cache_read - 0.028).abs() < 1e-6);
    }
}
