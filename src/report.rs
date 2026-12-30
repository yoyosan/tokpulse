use crate::engine::{percentile, rolling_7d_baselines, wall_effective};
use crate::model::{ProviderId, RequestRecord};
use jiff::{tz::TimeZone, Timestamp, ZonedDateTime};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const ECHARTS_JS: &str = include_str!("../assets/echarts.bundle.min.js");
const REPORT_TMPL: &str = include_str!("../assets/report-template.html");
const COMPARE_TMPL: &str = include_str!("../assets/compare-template.html");

fn day_str(ts: f64) -> String {
    Timestamp::from_second(ts as i64)
        .map(|dt| {
            dt.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn build_provider_payload(id: ProviderId, allr: &[RequestRecord]) -> Value {
    let valid: Vec<&RequestRecord> = allr
        .iter()
        .filter(|r| (0.0..=900.0).contains(&r.dur()))
        .collect();
    let recs: Vec<&RequestRecord> = allr.iter().filter(|r| r.is_clean_speed()).collect();
    let baselines = rolling_7d_baselines(allr);

    let mut days: BTreeMap<String, Vec<&RequestRecord>> = BTreeMap::new();
    let mut alldays: BTreeMap<String, Vec<&RequestRecord>> = BTreeMap::new();
    for r in &recs {
        days.entry(day_str(r.end)).or_default().push(*r);
    }
    for r in &valid {
        alldays.entry(day_str(r.end)).or_default().push(*r);
    }

    let mut model_counts: HashMap<&str, usize> = HashMap::new();
    for r in &recs {
        *model_counts.entry(r.model.as_str()).or_default() += 1;
    }
    let mut models: Vec<String> = model_counts.keys().map(|s| s.to_string()).collect();
    models.sort_by(|a, b| model_counts[b.as_str()].cmp(&model_counts[a.as_str()]));

    let daily: Vec<Value> = days
        .iter()
        .map(|(day, rs)| {
            let ars = alldays.get(day).map(|v| v.as_slice()).unwrap_or(&[]);
            let tps_v: Vec<f64> = rs.iter().filter_map(|r| r.tps()).collect();
            let dec_v: Vec<f64> = rs.iter().filter_map(|r| r.decode_tps()).collect();
            let ttft_v: Vec<f64> = ars.iter().filter_map(|r| r.ttft()).collect();
            let ptps_v: Vec<f64> = ars.iter().filter_map(|r| r.prompt_tps()).collect();
            let prate_v: Vec<f64> = ars.iter().filter_map(|r| r.prompt_rate()).collect();
            let (eff_day, _) = wall_effective(ars);
            let out_ars: u64 = ars.iter().map(|r| r.output_tokens).sum();
            let prompt_ars: u64 = ars.iter().map(|r| r.prompt_tokens()).sum();
            let mut by_model = serde_json::Map::new();
            let mut cost_by_model = serde_json::Map::new();
            for m in &models {
                let ms: Vec<f64> = rs.iter().filter(|r| &r.model == m).filter_map(|r| r.tps()).collect();
                if ms.len() >= 3 {
                    by_model.insert(m.clone(), json!(percentile(&ms, 0.5)));
                }
                let c: f64 = ars.iter().filter(|r| &r.model == m).map(|r| r.cost_usd()).sum();
                if c > 0.0 {
                    cost_by_model.insert(m.clone(), json!((c * 10000.0).round() / 10000.0));
                }
            }
            json!({
                "day": day,
                "n": rs.len(),
                "out": rs.iter().map(|r| r.output_tokens).sum::<u64>(),
                "wait_min": rs.iter().map(|r| r.dur()).sum::<f64>() / 60.0,
                "med": percentile(&tps_v, 0.5),
                "p10": percentile(&tps_v, 0.1),
                "p90": percentile(&tps_v, 0.9),
                "decode_med": percentile(&dec_v, 0.5),
                "ttft": percentile(&ttft_v, 0.5),
                "ttft_p90": percentile(&ttft_v, 0.9),
                "prompt_tps": percentile(&ptps_v, 0.5),
                "prompt_rate": percentile(&prate_v, 0.5),
                "think": ars.iter().map(|r| r.thinking_tokens).sum::<u64>() as f64 / out_ars.max(1) as f64,
                "text": ars.iter().map(|r| r.text_chars).sum::<u64>() as f64 / 4.0 / out_ars.max(1) as f64,
                "cache_hit": ars.iter().map(|r| r.cache_read_tokens).sum::<u64>() as f64 / prompt_ars.max(1) as f64,
                "ctx_med": percentile(&ars.iter().map(|r| r.prompt_tokens() as f64).collect::<Vec<_>>(), 0.5),
                "eff": eff_day,
                "model_min": ars.iter().map(|r| r.dur()).sum::<f64>() / 60.0,
                "tool_min": ars.iter().map(|r| r.total_gap()).sum::<f64>() / 60.0,
                "cost": ars.iter().map(|r| r.cost_usd()).sum::<f64>(),
                "cost_by_model": cost_by_model,
                "by_model": by_model,
            })
        })
        .collect();

    // Heatmap 7 x 24
    let mut hw: HashMap<(usize, usize), Vec<f64>> = HashMap::new();
    for r in &recs {
        if let (Ok(dt), Some(tps)) = (Timestamp::from_second(r.end as i64), r.tps()) {
            let l = dt.to_zoned_datetime(TimeZone::system());
            hw.entry((
                l.weekday().to_monday_zero_offset() as usize,
                l.hour() as usize,
            ))
            .or_default()
            .push(tps);
        }
    }
    let heat: Vec<Vec<Value>> = (0..7)
        .map(|wd| {
            (0..24)
                .map(|h| {
                    let xs = hw.get(&(wd, h)).map(|v| v.as_slice()).unwrap_or(&[]);
                    json!({ "med": percentile(xs, 0.5), "n": xs.len() })
                })
                .collect()
        })
        .collect();

    let by_model: Vec<Value> = models
        .iter()
        .filter_map(|m| {
            let rs: Vec<&RequestRecord> = recs.iter().copied().filter(|r| &r.model == m).collect();
            if rs.len() < 5 {
                return None;
            }
            let tps_v: Vec<f64> = rs.iter().filter_map(|r| r.tps()).collect();
            let ptps_v: Vec<f64> = rs.iter().filter_map(|r| r.prompt_tps()).collect();
            let ttft_v: Vec<f64> = rs.iter().filter_map(|r| r.ttft()).collect();
            let all_m: Vec<&RequestRecord> = allr.iter().filter(|r| &r.model == m).collect();
            let (eff_m, _) = wall_effective(&all_m);
            let out_s: u64 = all_m.iter().map(|r| r.output_tokens).sum();
            let tx_rs: Vec<&RequestRecord> = rs
                .iter()
                .copied()
                .filter(|r| r.text_chars > 0 && r.dur() >= 0.3)
                .collect();
            let vis_cps = if !tx_rs.is_empty() {
                Some(
                    tx_rs.iter().map(|r| r.text_chars).sum::<u64>() as f64
                        / tx_rs.iter().map(|r| r.dur()).sum::<f64>(),
                )
            } else {
                None
            };
            Some(json!({
                "k": m,
                "n": rs.len(),
                "med": percentile(&tps_v, 0.5),
                "med_7d": baselines.get(m).copied().or_else(|| percentile(&tps_v, 0.5)),
                "p90": percentile(&tps_v, 0.9),
                "prompt_tps": percentile(&ptps_v, 0.5),
                "ttft": percentile(&ttft_v, 0.5),
                "vis_cps": vis_cps,
                "out": out_s,
                "eff": eff_m,
                "cost": all_m.iter().map(|r| r.cost_usd()).sum::<f64>(),
            }))
        })
        .collect();

    let all_tps: Vec<f64> = recs.iter().filter_map(|r| r.tps()).collect();
    let all_dec: Vec<f64> = recs.iter().filter_map(|r| r.decode_tps()).collect();
    let long_tps: Vec<f64> = recs
        .iter()
        .filter(|r| r.output_tokens >= 500)
        .filter_map(|r| r.tps())
        .collect();
    let ttfts: Vec<f64> = valid.iter().filter_map(|r| r.ttft()).collect();
    let ptps: Vec<f64> = valid.iter().filter_map(|r| r.prompt_tps()).collect();
    let prefill: Vec<f64> = valid.iter().filter_map(|r| r.prefill_tps()).collect();
    let prate: Vec<f64> = valid.iter().filter_map(|r| r.prompt_rate()).collect();
    let act_all: f64 = valid.iter().map(|r| r.active_sec()).sum();
    let (eff_all, _) = wall_effective(&valid);
    let prompt_all: u64 = allr.iter().map(|r| r.prompt_tokens()).sum();
    let out_all: u64 = allr.iter().map(|r| r.output_tokens).sum();
    let latest_end = allr.iter().map(|r| r.end).fold(0.0_f64, f64::max);
    let cut7 = latest_end - 7.0 * 86_400.0;
    let cost7: f64 = allr
        .iter()
        .filter(|r| r.end >= cut7)
        .map(|r| r.cost_usd())
        .sum();
    let cache_saved_all: f64 = allr.iter().map(|r| r.cache_saved_usd()).sum();

    let ctx_buckets = build_buckets(
        &recs,
        &[
            (0, 20_000),
            (20_000, 50_000),
            (50_000, 100_000),
            (100_000, 200_000),
            (200_000, 500_000),
            (500_000, 1_000_000_000),
        ],
        |r| r.prompt_tokens(),
    );
    let olen_buckets = build_buckets(
        &recs,
        &[
            (20, 100),
            (100, 300),
            (300, 500),
            (500, 1_000),
            (1_000, 2_000),
            (2_000, 1_000_000_000),
        ],
        |r| r.output_tokens,
    );
    let tx_valid: Vec<&RequestRecord> = valid
        .iter()
        .copied()
        .filter(|r| r.text_chars > 0 && r.dur() >= 0.3)
        .collect();
    let vis_cps = if !tx_valid.is_empty() {
        Some(
            tx_valid.iter().map(|r| r.text_chars).sum::<u64>() as f64
                / tx_valid.iter().map(|r| r.dur()).sum::<f64>(),
        )
    } else {
        None
    };

    let mut long_recs: Vec<&RequestRecord> = recs
        .iter()
        .copied()
        .filter(|r| r.output_tokens >= 500)
        .collect();
    long_recs.sort_by(|a, b| {
        a.end
            .partial_cmp(&b.end)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let scatter: Vec<Value> = long_recs
        .into_iter()
        .rev()
        .take(4000)
        .map(|r| json!({ "t": r.end, "tps": (r.tps().unwrap_or(0.0) * 10.0).round() / 10.0, "o": r.output_tokens, "m": r.model, "ctx": r.prompt_tokens() }))
        .collect();

    json!({
        "meta": {
            "provider": id.slug(),
            "name": id.display_name(),
            "title": format!("{} throughput & prompt-processing history", id.display_name()),
            "accent": id.accent(),
            "heat_hue": id.heat_hue(),
            "strip_prefix": id.strip_prefix(),
            "price_date": "2026-12-17",
            "method": "Generated 100% locally by TokPulse (offline, zero telemetry).",
        },
        "generated": ZonedDateTime::now().strftime("%Y-%m-%d %H:%M").to_string(),
        "totals": {
            "n": recs.len(),
            "n_all": allr.len(),
            "out": out_all,
            "tok_total": prompt_all + out_all,
            "tok_prompt": prompt_all,
            "peak_ctx": allr.iter().map(|r| r.prompt_tokens()).max().unwrap_or(0),
            "cache_hit": allr.iter().map(|r| r.cache_read_tokens).sum::<u64>() as f64 / prompt_all.max(1) as f64,
            "wait_h": recs.iter().map(|r| r.dur()).sum::<f64>() / 3600.0,
            "med": percentile(&all_tps, 0.5),
            "med_7d": baselines.get("__default__").copied().or_else(|| percentile(&all_tps, 0.5)),
            "med_long": percentile(&long_tps, 0.5),
            "decode_med": percentile(&all_dec, 0.5),
            "vis_cps": vis_cps,
            "eff": eff_all,
            "model_share": valid.iter().map(|r| r.dur()).sum::<f64>() / act_all.max(1e-9),
            "ttft_med": percentile(&ttfts, 0.5),
            "ttft_p90": percentile(&ttfts, 0.9),
            "prompt_tps_med": percentile(&ptps, 0.5),
            "prefill_tps_med": percentile(&prefill, 0.5),
            "prompt_rate_med": percentile(&prate, 0.5),
            "first": days.keys().next().cloned().unwrap_or_default(),
            "last": days.keys().next_back().cloned().unwrap_or_default(),
            "cost": allr.iter().map(|r| r.cost_usd()).sum::<f64>(),
            "cost7": cost7,
            "cache_saved": cache_saved_all,
            "price_date": "2026-12-17",
        },
        "models": models,
        "daily": daily,
        "heat": heat,
        "ctx": ctx_buckets,
        "olen": olen_buckets,
        "scatter": scatter,
        "by_model": by_model,
        "extra_tables": [],
    })
}

fn build_buckets<F>(recs: &[&RequestRecord], ranges: &[(u64, u64)], key: F) -> Vec<Value>
where
    F: Fn(&RequestRecord) -> u64,
{
    ranges
        .iter()
        .filter_map(|&(lo, hi)| {
            let matching: Vec<&RequestRecord> = recs
                .iter()
                .copied()
                .filter(|r| {
                    let k = key(r);
                    k >= lo && k < hi
                })
                .collect();
            if matching.len() < 3 {
                return None;
            }
            let tps: Vec<f64> = matching.iter().filter_map(|r| r.tps()).collect();
            let ttfts: Vec<f64> = matching.iter().filter_map(|r| r.ttft()).collect();
            Some(json!({
                "lo": lo,
                "hi": hi,
                "n": matching.len(),
                "med": percentile(&tps, 0.5),
                "p25": percentile(&tps, 0.25),
                "p75": percentile(&tps, 0.75),
                "ttft": percentile(&ttfts, 0.5),
            }))
        })
        .collect()
}

fn safe_json(v: &Value) -> String {
    v.to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

fn atomic_write_private(out: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = out.with_extension(format!("html.tmp.{}", std::process::id()));
    std::fs::write(&tmp, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, out).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub fn write_provider_html(payload: &Value, nav: &[Value], out: &Path) -> std::io::Result<()> {
    let mut enriched = payload.clone();
    if let Some(obj) = enriched.as_object_mut() {
        obj.insert("nav".to_string(), json!(nav));
    }
    let html = REPORT_TMPL
        .replace("/*__DATA__*/null", &safe_json(&enriched))
        .replace("/*__ECHARTS__*/", ECHARTS_JS);
    atomic_write_private(out, &html)
}

pub fn write_compare_html(providers: &[Value], out: &Path) -> std::io::Result<()> {
    // Strip unused per-request scatter arrays from compare.html to keep it fast and slim.
    let slim: Vec<Value> = providers
        .iter()
        .map(|p| {
            let mut c = p.clone();
            if let Some(obj) = c.as_object_mut() {
                obj.remove("scatter");
                obj.remove("heat");
                obj.remove("ctx");
                obj.remove("olen");
            }
            c
        })
        .collect();
    let data = json!({
        "generated": ZonedDateTime::now().strftime("%Y-%m-%d %H:%M").to_string(),
        "providers": slim,
    });
    let html = COMPARE_TMPL
        .replace("/*__DATA__*/null", &safe_json(&data))
        .replace("/*__ECHARTS__*/", ECHARTS_JS);
    atomic_write_private(out, &html)
}

/// Shared report generator used by both CLI (`tokpulse report`) and tray.
/// Syncs local agent logs into SQLite (`full_sync = true` scans all logs; `false` scans
/// only files modified in the last 24h), then renders each provider dashboard one at a time
/// from SQLite so historical records are never held in memory all at once.
pub fn regenerate_all_reports(
    dir: &Path,
    full_sync: bool,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    std::fs::create_dir_all(dir)?;
    if full_sync || crate::db::total_request_count() == 0 {
        crate::providers::sync_all_to_db(None);
    } else {
        let cutoff =
            std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(86_400));
        crate::providers::sync_all_to_db(cutoff);
    }
    crate::db::checkpoint_wal();

    let mut payloads = Vec::new();
    let mut nav = Vec::new();
    for id in ProviderId::ALL {
        let recs = crate::db::load_provider_records(id);
        if recs.is_empty() {
            continue;
        }
        let payload = build_provider_payload(id, &recs);
        drop(recs);
        nav.push(json!({
            "slug": id.slug(),
            "name": id.display_name(),
            "accent": id.accent(),
        }));
        payloads.push((id, payload));
    }
    let raw_payloads: Vec<Value> = payloads.iter().map(|(_, p)| p.clone()).collect();
    let mut written = Vec::new();
    for (id, payload) in &payloads {
        let html_path = dir.join(format!("{}.html", id.slug()));
        write_provider_html(payload, &nav, &html_path)?;
        written.push(html_path);
    }
    let cmp_path = dir.join("compare.html");
    write_compare_html(&raw_payloads, &cmp_path)?;
    written.push(cmp_path);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rec(start: f64, end: f64, out: u64, prompt_cr: u64, sess: &str) -> RequestRecord {
        RequestRecord {
            provider: ProviderId::Claude,
            start,
            end,
            first_block: Some(start + 1.0),
            output_tokens: out,
            input_tokens: 1_000,
            cache_read_tokens: prompt_cr,
            cache_write_tokens: 0,
            thinking_tokens: 50,
            text_chars: out * 3,
            model: "claude-opus-5-5".to_string(),
            session_id: sess.to_string(),
            request_id: format!("rep:{:.3}", start),
            project: "demo".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: vec![],
        }
    }

    #[test]
    fn report_payload_populates_decode_buckets_and_cost7() {
        let base_t = 1_797_000_000.0;
        let recs = vec![
            mk_rec(base_t, base_t + 10.0, 900, 30_000, "s1"),
            mk_rec(base_t + 20.0, base_t + 30.0, 900, 30_000, "s1"),
            mk_rec(base_t + 40.0, base_t + 50.0, 900, 30_000, "s1"),
            mk_rec(base_t + 60.0, base_t + 70.0, 900, 30_000, "s1"),
            mk_rec(base_t + 80.0, base_t + 90.0, 900, 30_000, "s1"),
        ];
        let payload = build_provider_payload(ProviderId::Claude, &recs);
        let t = &payload["totals"];
        // 900 tok / 10s = 90 tok/s; pure decode = 900 / (10 - 1) = 100 tok/s
        assert!((t["med"].as_f64().unwrap() - 90.0).abs() < 1e-6);
        assert!((t["decode_med"].as_f64().unwrap() - 100.0).abs() < 1e-6);
        assert!(t["cost7"].as_f64().unwrap() > 0.0);
        assert!(t["cache_saved"].as_f64().unwrap() > 0.0);
        assert!(!payload["ctx"].as_array().unwrap().is_empty());
        assert!(!payload["olen"].as_array().unwrap().is_empty());
    }

    #[test]
    fn safe_json_escapes_html_script_breakers() {
        let v = json!({"name": "</script><img src=x>&"});
        let escaped = safe_json(&v);
        assert!(!escaped.contains("</script>"));
        assert!(escaped.contains("\\u003c/script\\u003e"));
        assert!(escaped.contains("\\u0026"));
    }
}
