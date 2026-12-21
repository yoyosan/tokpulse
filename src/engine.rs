use crate::model::{Diagnosis, ProviderId, RequestRecord};
use std::collections::{HashMap, HashSet};

pub const TOOL_GAP_MAX_SEC: f64 = 600.0;

pub fn percentile(xs: &[f64], q: f64) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let k = (s.len() - 1) as f64 * q;
    let lo = k.floor() as usize;
    let hi = (lo + 1).min(s.len() - 1);
    Some(s[lo] + (s[hi] - s[lo]) * (k - lo as f64))
}

/// Merge overlapping `[start, end]` intervals to compute true wall-clock duration
/// across concurrent sessions / subagents without double-counting overlap.
pub fn merged_duration(intervals: &[(f64, f64)]) -> f64 {
    let mut valid: Vec<(f64, f64)> = intervals.iter().copied().filter(|(s, e)| e > s).collect();
    if valid.is_empty() {
        return 0.0;
    }
    valid.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut total = 0.0;
    let (mut cur_s, mut cur_e) = valid[0];
    for &(s, e) in &valid[1..] {
        if s <= cur_e {
            cur_e = cur_e.max(e);
        } else {
            total += cur_e - cur_s;
            cur_s = s;
            cur_e = e;
        }
    }
    total + (cur_e - cur_s)
}

/// Populate `tool_exec_sec` on records that didn't already split tool vs harness time.
pub fn fill_session_gaps(recs: &mut [RequestRecord]) {
    let mut by_sess: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (idx, r) in recs.iter().enumerate() {
        by_sess
            .entry((r.project.clone(), r.session_id.clone()))
            .or_default()
            .push(idx);
    }
    for idxs in by_sess.values_mut() {
        idxs.sort_by(|&a, &b| {
            recs[a]
                .start
                .partial_cmp(&recs[b].start)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut prev_end: Option<f64> = None;
        for &i in idxs.iter() {
            if recs[i].tool_exec_sec == 0.0 && recs[i].harness_sec == 0.0 {
                if let Some(pe) = prev_end {
                    let gap = recs[i].start - pe;
                    // Only attribute gaps to local tools when we have positive tool evidence
                    // (and allow long builds/tests up to TOOL_GAP_MAX_SEC when tool names exist).
                    if !recs[i].prev_tools.is_empty() && gap > 0.0 && gap <= TOOL_GAP_MAX_SEC {
                        recs[i].tool_exec_sec = gap;
                    }
                }
            }
            prev_end = Some(match prev_end {
                Some(pe) => pe.max(recs[i].end),
                None => recs[i].end,
            });
        }
    }
}

/// Compute wall-clock effective tok/s (merged across parallel sessions) and active session count.
pub fn wall_effective(recs: &[&RequestRecord]) -> (Option<f64>, usize) {
    if recs.is_empty() {
        return (None, 0);
    }
    let tok: u64 = recs.iter().map(|r| r.output_tokens).sum();
    let intervals: Vec<(f64, f64)> = recs
        .iter()
        .map(|r| (r.start - r.total_gap(), r.end))
        .collect();
    let wall = merged_duration(&intervals);
    let sessions: HashSet<&str> = recs.iter().map(|r| r.session_id.as_str()).collect();
    (
        if wall > 0.0 {
            Some(tok as f64 / wall)
        } else {
            None
        },
        sessions.len(),
    )
}

/// Lightweight UI/plan/bookkeeping tools that complete in milliseconds and should not
/// absorb wall-clock duration when batched in parallel with real execution tools.
fn is_instant_meta_tool(name: &str) -> bool {
    matches!(
        name,
        "TodoWrite"
            | "TaskCreate"
            | "TaskUpdate"
            | "TaskList"
            | "TaskGet"
            | "ToolSearch"
            | "update_plan"
            | "update_focus"
            | "update_steps"
            | "mcp__ccd_turn__update_plan"
            | "mcp__ccd_turn__wrap_up"
    ) || name.ends_with("__update_plan")
        || name.ends_with("__wrap_up")
}

/// Attribute tool execution time to specific tool names, sorted slowest first.
pub fn slowest_tools(recs: &[&RequestRecord]) -> Vec<(String, f64)> {
    let mut map: HashMap<String, f64> = HashMap::new();
    for r in recs {
        if r.tool_exec_sec > 0.1 && !r.prev_tools.is_empty() {
            let substantive: Vec<&String> = r
                .prev_tools
                .iter()
                .filter(|t| !is_instant_meta_tool(t))
                .collect();
            if !substantive.is_empty() {
                let share = r.tool_exec_sec / substantive.len() as f64;
                for t in substantive {
                    *map.entry(t.clone()).or_default() += share;
                }
            } else {
                let share = r.tool_exec_sec / r.prev_tools.len() as f64;
                for t in &r.prev_tools {
                    *map.entry(t.clone()).or_default() += share;
                }
            }
        }
    }
    let mut out: Vec<(String, f64)> = map.into_iter().collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Compute rolling 7-day baseline tok/s per model (falls back to all-time median if <5 recent reqs).
pub fn rolling_7d_baselines(recs: &[RequestRecord]) -> HashMap<String, f64> {
    let latest_end = recs.iter().map(|r| r.end).fold(0.0_f64, f64::max);
    let cutoff = latest_end - 7.0 * 86_400.0;
    let mut all_by_m: HashMap<String, Vec<f64>> = HashMap::new();
    let mut rec_by_m: HashMap<String, Vec<f64>> = HashMap::new();
    let mut all_tps = Vec::new();
    let mut rec_tps = Vec::new();

    for r in recs {
        if let Some(t) = r.tps() {
            all_by_m.entry(r.model.clone()).or_default().push(t);
            all_tps.push(t);
            if r.end >= cutoff {
                rec_by_m.entry(r.model.clone()).or_default().push(t);
                rec_tps.push(t);
            }
        }
    }

    let mut out = HashMap::new();
    if let Some(def) = if rec_tps.len() >= 5 {
        percentile(&rec_tps, 0.5)
    } else {
        percentile(&all_tps, 0.5)
    } {
        out.insert("__default__".to_string(), def);
    }
    for (m, xs) in all_by_m {
        let med = match rec_by_m.get(&m) {
            Some(rxs) if rxs.len() >= 5 => percentile(rxs, 0.5),
            _ => percentile(&xs, 0.5),
        };
        if let Some(v) = med {
            out.insert(m, v);
        }
    }
    out
}

/// 4-way Bottleneck Diagnosis Engine: separates model slowdown, cache-miss prefill,
/// provider queue, compaction risk, local tools/harness overhead, and hidden thinking.
pub fn diagnose_window(
    provider: ProviderId,
    window: &[&RequestRecord],
    baselines: &HashMap<String, f64>,
) -> Option<Diagnosis> {
    if window.is_empty() {
        return None;
    }
    let clean: Vec<&RequestRecord> = window
        .iter()
        .copied()
        .filter(|r| r.is_clean_speed())
        .collect();
    let tok: u64 = window.iter().map(|r| r.output_tokens).sum();
    let model_sec: f64 = window.iter().map(|r| r.dur().max(0.0)).sum();
    let tool_sec: f64 = window.iter().map(|r| r.tool_exec_sec).sum();
    let harness_sec: f64 = window.iter().map(|r| r.harness_sec).sum();
    let act = model_sec + tool_sec + harness_sec;
    if act <= 0.0 {
        return None;
    }

    let model_tps = if !clean.is_empty() {
        let c_tok: u64 = clean.iter().map(|r| r.output_tokens).sum();
        let c_sec: f64 = clean.iter().map(|r| r.dur()).sum();
        c_tok as f64 / c_sec.max(0.1)
    } else {
        tok as f64 / model_sec.max(0.1)
    };
    let (eff_opt, n_sess) = wall_effective(window);
    let eff_tps = eff_opt.unwrap_or(tok as f64 / act);
    // Select latest by maximum completion timestamp rather than assuming sorted input.
    let latest = *window.iter().max_by(|a, b| {
        a.end
            .partial_cmp(&b.end)
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    // Per-model cohort for apples-to-apples slowdown comparison against that exact model's baseline.
    let same_model_tps: Vec<f64> = clean
        .iter()
        .filter(|r| r.model == latest.model)
        .filter_map(|r| r.tps())
        .collect();
    let same_model_tok: u64 = window
        .iter()
        .filter(|r| r.model == latest.model)
        .map(|r| r.output_tokens)
        .sum();
    let latest_model_med = percentile(&same_model_tps, 0.5);
    let exact_base = baselines.get(&latest.model).copied();
    let display_base = exact_base.or_else(|| baselines.get("__default__").copied());

    let ttfts: Vec<f64> = window.iter().filter_map(|r| r.ttft()).collect();
    let ttft_med = percentile(&ttfts, 0.5);
    let prompt_tot: u64 = window.iter().map(|r| r.prompt_tokens()).sum();
    let cache_tot: u64 = window.iter().map(|r| r.cache_read_tokens).sum();
    let cache_hit = if prompt_tot >= 100 {
        Some(cache_tot as f64 / prompt_tot as f64)
    } else {
        None
    };
    let think_share =
        window.iter().map(|r| r.thinking_tokens).sum::<u64>() as f64 / tok.max(1) as f64;
    let non_model_share = (tool_sec + harness_sec) / act;
    let tools = slowest_tools(window);

    let sess_suffix = if n_sess > 1 {
        format!(" · {n_sess} sessions")
    } else {
        String::new()
    };
    let detail = format!(
        "Time: model {:.0}% · tools {:.0}% · harness {:.0}%{}",
        model_sec / act * 100.0,
        tool_sec / act * 100.0,
        harness_sec / act * 100.0,
        sess_suffix
    );

    // 1. Check TTFT-driven causes (cache miss & provider queue) BEFORE model_slow so
    //    queue/prefill lag is not masked as "Model slow".
    if let (Some(tt), Some(ch)) = (ttft_med, cache_hit) {
        if tt >= 4.0 && ch < 0.55 && (prompt_tot / window.len() as u64) >= 15_000 {
            return Some(Diagnosis {
                badge: "🟠",
                category: "cache_miss_prefill",
                headline: format!(
                    "Cache-miss prefill: TTFT {:.1}s (cache hit {:.0}%)",
                    tt,
                    ch * 100.0
                ),
                detail: "KV cache invalidated — check dynamic system prompt/hooks".to_string(),
            });
        }
        if tt >= 5.5 && ch >= 0.80 {
            return Some(Diagnosis {
                badge: "🟠",
                category: "provider_queue",
                headline: format!(
                    "Provider queue / prefill lag: TTFT {:.1}s (cache {:.0}%)",
                    tt,
                    ch * 100.0
                ),
                detail,
            });
        }
    }
    // 3. Per-model slowdown check: median vs exact model 7d median baseline (never __default__).
    if let (Some(b), Some(cur_med)) = (exact_base, latest_model_med) {
        if b > 10.0 && (same_model_tps.len() >= 2 || same_model_tok >= 300) && cur_med < b * 0.65 {
            let drop = (1.0 - cur_med / b) * 100.0;
            return Some(Diagnosis {
                badge: "🔴",
                category: "model_slow",
                headline: format!(
                    "Model slow: {} at {:.0} tok/s (-{:.0}% vs {:.0} 7d base, n={})",
                    provider.short_model(&latest.model),
                    cur_med,
                    drop,
                    b,
                    same_model_tps.len()
                ),
                detail,
            });
        }
    }
    if non_model_share >= 0.35 {
        let culprit = tools
            .first()
            .map(|(n, s)| format!("{n} {:.0}s", s))
            .unwrap_or_else(|| {
                if harness_sec > tool_sec {
                    "harness hooks"
                } else {
                    "local tools"
                }
                .to_string()
            });
        return Some(Diagnosis {
            badge: "🟡",
            category: "tools_harness",
            headline: format!(
                "Tools/harness bound ({:.0}%): {} · model {:.0} tok/s",
                non_model_share * 100.0,
                culprit,
                model_tps
            ),
            detail,
        });
    }
    if think_share >= 0.50 && tok >= 200 {
        return Some(Diagnosis {
            badge: "🟣",
            category: "thinking_heavy",
            headline: format!(
                "Thinking-heavy: {:.0}% reasoning (model {:.0} · eff {:.0} tok/s)",
                think_share * 100.0,
                model_tps,
                eff_tps
            ),
            detail,
        });
    }
    let display_tps = latest_model_med.unwrap_or(model_tps);
    let vs = display_base
        .map(|b| format!(" ({:+.0}% vs {:.0} 7d)", (display_tps / b - 1.0) * 100.0, b))
        .unwrap_or_default();
    Some(Diagnosis {
        badge: "🟢",
        category: "healthy",
        headline: format!(
            "Healthy: {} {:.0} tok/s{} · {:.0} eff",
            provider.short_model(&latest.model),
            display_tps,
            vs,
            eff_tps
        ),
        detail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_req(start: f64, end: f64, out: u64, tool: f64, tools: &[&str]) -> RequestRecord {
        RequestRecord {
            provider: ProviderId::Claude,
            start,
            end,
            first_block: Some(start + 1.0),
            output_tokens: out,
            input_tokens: 1_000,
            cache_read_tokens: 49_000,
            cache_write_tokens: 0,
            thinking_tokens: 50,
            text_chars: 1_000,
            model: "claude-opus-5-5".to_string(),
            session_id: "s1".to_string(),
            request_id: String::new(),
            project: "demo".to_string(),
            is_subagent: false,
            tool_exec_sec: tool,
            harness_sec: 0.0,
            prev_tools: tools.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn merges_overlapping_parallel_intervals() {
        let d = merged_duration(&[(0.0, 10.0), (5.0, 15.0), (20.0, 25.0)]);
        assert!((d - 20.0).abs() < 1e-6);
    }

    #[test]
    fn diagnoses_model_slowdown_vs_baseline() {
        let r1 = mk_req(0.0, 10.0, 400, 0.0, &[]); // 40 tok/s
        let r2 = mk_req(11.0, 21.0, 400, 0.0, &[]);
        let mut base = HashMap::new();
        base.insert("claude-opus-5-5".to_string(), 100.0);
        let d = diagnose_window(ProviderId::Claude, &[&r1, &r2], &base).unwrap();
        assert_eq!(d.category, "model_slow");
    }

    #[test]
    fn diagnoses_tools_bound_with_culprit() {
        let r1 = mk_req(0.0, 5.0, 500, 12.0, &["run_command"]);
        let mut base = HashMap::new();
        base.insert("claude-opus-5-5".to_string(), 100.0);
        let d = diagnose_window(ProviderId::Claude, &[&r1], &base).unwrap();
        assert_eq!(d.category, "tools_harness");
        assert!(d.headline.contains("run_command"));
    }

    #[test]
    fn slowest_tools_excludes_instant_meta_tools_in_parallel_batches() {
        let r_mixed = mk_req(
            0.0,
            5.0,
            500,
            60.0,
            &["Bash", "mcp__ccd_turn__update_plan", "TodoWrite"],
        );
        let top = slowest_tools(&[&r_mixed]);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, "Bash");
        assert!((top[0].1 - 60.0).abs() < 1e-6);

        // If a turn only ran a metadata tool, still attribute it rather than dropping time
        let r_solo = mk_req(10.0, 12.0, 200, 2.0, &["mcp__ccd_turn__update_plan"]);
        let solo = slowest_tools(&[&r_solo]);
        assert_eq!(solo.len(), 1);
        assert_eq!(solo[0].0, "mcp__ccd_turn__update_plan");
        assert!((solo[0].1 - 2.0).abs() < 1e-6);
    }

    #[test]
    fn diagnoses_cache_bust_queue_thinking_and_healthy() {
        let mut base = HashMap::new();
        base.insert("claude-opus-5-5".to_string(), 100.0);

        // Cache-miss prefill (TTFT >= 4s, cache < 55%, prompt >= 15k)
        let mut bust = mk_req(0.0, 10.0, 800, 0.0, &[]);
        bust.first_block = Some(5.5);
        bust.input_tokens = 25_000;
        bust.cache_read_tokens = 5_000;
        assert_eq!(
            diagnose_window(ProviderId::Claude, &[&bust], &base)
                .unwrap()
                .category,
            "cache_miss_prefill"
        );

        // Provider queue (TTFT >= 5.5s, cache >= 80%)
        let mut queue = mk_req(0.0, 12.0, 900, 0.0, &[]);
        queue.first_block = Some(6.5);
        queue.cache_read_tokens = 50_000;
        assert_eq!(
            diagnose_window(ProviderId::Claude, &[&queue], &base)
                .unwrap()
                .category,
            "provider_queue"
        );

        // Thinking-heavy (>=50% reasoning)
        let mut think = mk_req(0.0, 5.0, 500, 0.0, &[]);
        think.thinking_tokens = 350;
        assert_eq!(
            diagnose_window(ProviderId::Claude, &[&think], &base)
                .unwrap()
                .category,
            "thinking_heavy"
        );

        // Healthy
        let ok = mk_req(0.0, 5.0, 500, 0.5, &[]);
        assert_eq!(
            diagnose_window(ProviderId::Claude, &[&ok], &base)
                .unwrap()
                .category,
            "healthy"
        );
    }

    #[test]
    fn fills_session_gaps_only_with_tool_evidence() {
        let mut recs = vec![
            mk_req(0.0, 5.0, 200, 0.0, &[]),
            mk_req(15.0, 20.0, 200, 0.0, &["Bash"]), // 10s tool gap -> filled
            mk_req(50.0, 55.0, 200, 0.0, &[]),       // 30s human pause -> NOT attributed to tools
            mk_req(205.0, 210.0, 200, 0.0, &["cargo_test"]), // 150s long build/test -> filled!
        ];
        fill_session_gaps(&mut recs);
        assert!((recs[0].tool_exec_sec - 0.0).abs() < 1e-6);
        assert!((recs[1].tool_exec_sec - 10.0).abs() < 1e-6);
        assert!((recs[2].tool_exec_sec - 0.0).abs() < 1e-6);
        assert!((recs[3].tool_exec_sec - 150.0).abs() < 1e-6);
    }

    #[test]
    fn mixed_models_do_not_trigger_false_slowdown() {
        let mut slow_large = mk_req(0.0, 10.0, 400, 0.0, &[]); // 40 tok/s (normal for model A)
        slow_large.model = "claude-fable-5-2".to_string();
        let mut fast_small = mk_req(11.0, 13.0, 200, 0.0, &[]); // 100 tok/s (normal for model B)
        fast_small.model = "claude-haiku-5".to_string();
        let mut base = HashMap::new();
        base.insert("claude-fable-5-2".to_string(), 40.0);
        base.insert("claude-haiku-5".to_string(), 100.0);
        let d = diagnose_window(ProviderId::Claude, &[&slow_large, &fast_small], &base).unwrap();
        assert_eq!(d.category, "healthy");
    }

    #[test]
    fn wall_effective_merges_parallel_sessions() {
        let mut r1 = mk_req(0.0, 10.0, 500, 0.0, &[]);
        let mut r2 = mk_req(0.0, 10.0, 500, 0.0, &[]);
        r1.session_id = "s1".to_string();
        r2.session_id = "s2".to_string();
        let (eff, sessions) = wall_effective(&[&r1, &r2]);
        assert_eq!(sessions, 2);
        // 1000 total tokens in 10s merged wall-clock -> 100 tok/s
        assert!((eff.unwrap() - 100.0).abs() < 1e-6);
    }
}
