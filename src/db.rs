use crate::engine::percentile;
use crate::model::{ProviderId, RequestRecord};
use jiff::{tz::TimeZone, Timestamp};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const FIVE_HOURS_SECS: f64 = 5.0 * 3600.0;

#[derive(Debug, Clone, Serialize)]
pub struct WarehouseStats {
    pub path: String,
    pub size_bytes: u64,
    pub total_requests: u64,
    pub retained_days: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockProviderSummary {
    pub provider: ProviderId,
    pub block_start: f64,
    pub resets_in_secs: f64,
    pub reqs: u64,
    pub tokens: u64,
    pub med_tps: Option<f64>,
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockOverview {
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub total_cache_saved_usd: f64,
    pub min_resets_in_secs: Option<f64>,
    pub providers: Vec<BlockProviderSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DailyRow {
    pub day: String,
    pub reqs: u64,
    pub med_tps: Option<f64>,
    pub cache_hit_pct: f64,
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
    pub is_slow_day: bool,
}

pub fn db_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse")
        .join("history.db")
}

fn open_db() -> rusqlite::Result<Connection> {
    open_db_at(&db_path())
}

fn open_db_at(p: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(p)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS requests (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             provider TEXT NOT NULL,
             model TEXT NOT NULL,
             session_id TEXT NOT NULL,
             project TEXT NOT NULL,
             start_ts REAL NOT NULL,
             end_ts REAL NOT NULL,
             first_block REAL,
             output_tokens INTEGER NOT NULL,
             input_tokens INTEGER NOT NULL,
             cache_read_tokens INTEGER NOT NULL,
             cache_write_tokens INTEGER NOT NULL,
             thinking_tokens INTEGER NOT NULL,
             text_chars INTEGER NOT NULL,
             tool_exec_sec REAL NOT NULL,
             harness_sec REAL NOT NULL,
             cost_usd REAL NOT NULL,
             cache_saved_usd REAL NOT NULL,
             UNIQUE(provider, session_id, start_ts, output_tokens)
         );
         CREATE INDEX IF NOT EXISTS idx_req_end ON requests(end_ts);
         CREATE INDEX IF NOT EXISTS idx_req_prov_end ON requests(provider, end_ts);",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

pub fn upsert_records(recs: &[RequestRecord]) {
    if recs.is_empty() {
        return;
    }
    let Ok(mut conn) = open_db() else { return };
    let Ok(tx) = conn.transaction() else { return };
    {
        let Ok(mut stmt) = tx.prepare_cached(
            "INSERT OR IGNORE INTO requests (
                provider, model, session_id, project, start_ts, end_ts, first_block,
                output_tokens, input_tokens, cache_read_tokens, cache_write_tokens,
                thinking_tokens, text_chars, tool_exec_sec, harness_sec, cost_usd, cache_saved_usd
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        ) else {
            return;
        };
        for r in recs {
            let start_rounded = (r.start * 1000.0).round() / 1000.0;
            let _ = stmt.execute(params![
                r.provider.slug(),
                r.model,
                r.session_id,
                r.project,
                start_rounded,
                r.end,
                r.first_block,
                r.output_tokens as i64,
                r.input_tokens as i64,
                r.cache_read_tokens as i64,
                r.cache_write_tokens as i64,
                r.thinking_tokens as i64,
                r.text_chars as i64,
                r.tool_exec_sec,
                r.harness_sec,
                r.cost_usd(),
                r.cache_saved_usd(),
            ]);
        }
    }
    let _ = tx.commit();
}

pub fn baselines_from_db(now: f64) -> HashMap<ProviderId, HashMap<String, f64>> {
    let mut out = HashMap::new();
    let Ok(conn) = open_db() else { return out };
    let cutoff = now - 7.0 * 86_400.0;

    for id in ProviderId::ALL {
        let mut by_model: HashMap<String, Vec<f64>> = HashMap::new();
        let mut all_tps = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT model, output_tokens, (end_ts - start_ts) AS dur
             FROM requests
             WHERE provider = ?1 AND end_ts >= ?2 AND output_tokens >= 20
               AND (end_ts - start_ts) BETWEEN 0.3 AND 900.0",
        ) {
            if let Ok(rows) = stmt.query_map(params![id.slug(), cutoff], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as f64,
                    row.get::<_, f64>(2)?,
                ))
            }) {
                for (m, tok, dur) in rows.flatten() {
                    let tps = tok / dur;
                    if tps <= 600.0 {
                        all_tps.push(tps);
                        by_model.entry(m).or_default().push(tps);
                    }
                }
            }
        }
        let mut map = HashMap::new();
        if let Some(def) = percentile(&all_tps, 0.5) {
            map.insert("__default__".to_string(), def);
        }
        for (m, xs) in by_model {
            if xs.len() >= 3 {
                if let Some(v) = percentile(&xs, 0.5) {
                    map.insert(m, v);
                }
            }
        }
        if !map.is_empty() {
            out.insert(id, map);
        }
    }
    out
}

pub fn five_hour_block_overview(now: f64) -> BlockOverview {
    let cutoff = now - FIVE_HOURS_SECS;
    let Ok(conn) = open_db() else {
        return BlockOverview {
            total_tokens: 0,
            total_cost_usd: 0.0,
            total_cache_saved_usd: 0.0,
            min_resets_in_secs: None,
            providers: vec![],
        };
    };

    let mut providers = Vec::new();
    let mut total_tokens = 0u64;
    let mut total_cost = 0.0;
    let mut total_saved = 0.0;
    let mut min_reset: Option<f64> = None;

    for id in ProviderId::ALL {
        let mut reqs = 0u64;
        let mut toks = 0u64;
        let mut cost = 0.0;
        let mut saved = 0.0;
        let mut first_ts: Option<f64> = None;
        let mut tps_xs = Vec::new();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT start_ts, end_ts, output_tokens, input_tokens, cache_read_tokens,
                    cache_write_tokens, cost_usd, cache_saved_usd
             FROM requests
             WHERE provider = ?1 AND end_ts >= ?2
             ORDER BY start_ts ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![id.slug(), cutoff], |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, f64>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, i64>(3)? as u64,
                    row.get::<_, i64>(4)? as u64,
                    row.get::<_, i64>(5)? as u64,
                    row.get::<_, f64>(6)?,
                    row.get::<_, f64>(7)?,
                ))
            }) {
                for (st, en, out_t, in_t, cr, cw, c, sv) in rows.flatten() {
                    if first_ts.is_none() {
                        first_ts = Some(st);
                    }
                    reqs += 1;
                    toks += out_t + in_t + cr + cw;
                    cost += c;
                    saved += sv;
                    let dur = en - st;
                    if out_t >= 20 && (0.3..=900.0).contains(&dur) {
                        let t = out_t as f64 / dur;
                        if t <= 600.0 {
                            tps_xs.push(t);
                        }
                    }
                }
            }
        }

        if let Some(bs) = first_ts {
            let resets_in = ((bs + FIVE_HOURS_SECS) - now).max(0.0);
            min_reset = Some(match min_reset {
                Some(m) => m.min(resets_in),
                None => resets_in,
            });
            total_tokens += toks;
            total_cost += cost;
            total_saved += saved;
            providers.push(BlockProviderSummary {
                provider: id,
                block_start: bs,
                resets_in_secs: resets_in,
                reqs,
                tokens: toks,
                med_tps: percentile(&tps_xs, 0.5),
                cost_usd: cost,
                cache_saved_usd: saved,
            });
        }
    }

    BlockOverview {
        total_tokens,
        total_cost_usd: total_cost,
        total_cache_saved_usd: total_saved,
        min_resets_in_secs: min_reset,
        providers,
    }
}

#[derive(Default)]
struct DayAccum {
    reqs: u64,
    tps_xs: Vec<f64>,
    cache_read: u64,
    prompt_total: u64,
    cost_usd: f64,
    cache_saved_usd: f64,
}

pub fn daily_summary(days: usize, now: f64) -> Vec<DailyRow> {
    let Ok(conn) = open_db() else { return vec![] };
    let cutoff = now - (days.max(1) as f64) * 86_400.0;
    let mut by_day: BTreeMap<String, DayAccum> = BTreeMap::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT start_ts, end_ts, output_tokens, input_tokens, cache_read_tokens,
                cache_write_tokens, cost_usd, cache_saved_usd
         FROM requests
         WHERE end_ts >= ?1",
    ) {
        if let Ok(rows) = stmt.query_map(params![cutoff], |row| {
            Ok((
                row.get::<_, f64>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, i64>(2)? as u64,
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)? as u64,
                row.get::<_, i64>(5)? as u64,
                row.get::<_, f64>(6)?,
                row.get::<_, f64>(7)?,
            ))
        }) {
            for (st, en, out_t, in_t, cr, cw, c, sv) in rows.flatten() {
                let day = Timestamp::from_second(en as i64)
                    .map(|ts| {
                        ts.to_zoned_datetime(TimeZone::system())
                            .strftime("%Y-%m-%d")
                            .to_string()
                    })
                    .unwrap_or_default();
                let entry = by_day.entry(day).or_default();
                entry.reqs += 1;
                let dur = en - st;
                if out_t >= 20 && (0.3..=900.0).contains(&dur) {
                    let t = out_t as f64 / dur;
                    if t <= 600.0 {
                        entry.tps_xs.push(t);
                    }
                }
                entry.cache_read += cr;
                entry.prompt_total += in_t + cr + cw;
                entry.cost_usd += c;
                entry.cache_saved_usd += sv;
            }
        }
    }

    let all_meds: Vec<f64> = by_day
        .values()
        .filter_map(|v| percentile(&v.tps_xs, 0.5))
        .collect();
    let overall_med = percentile(&all_meds, 0.5).unwrap_or(0.0);

    let mut out: Vec<DailyRow> = by_day
        .into_iter()
        .map(|(day, a)| {
            let med = percentile(&a.tps_xs, 0.5);
            let slow = med
                .map(|m| overall_med > 10.0 && m < overall_med * 0.72)
                .unwrap_or(false);
            DailyRow {
                day,
                reqs: a.reqs,
                med_tps: med,
                cache_hit_pct: if a.prompt_total > 0 {
                    a.cache_read as f64 / a.prompt_total as f64 * 100.0
                } else {
                    0.0
                },
                cost_usd: a.cost_usd,
                cache_saved_usd: a.cache_saved_usd,
                is_slow_day: slow,
            }
        })
        .collect();
    out.reverse();
    out
}

pub fn warehouse_stats() -> WarehouseStats {
    let p = db_path();
    let size_bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    let mut total_requests = 0u64;
    let mut retained_days = 0u64;
    if let Ok(conn) = open_db() {
        if let Ok(n) = conn.query_row("SELECT COUNT(*) FROM requests", [], |r| r.get::<_, i64>(0)) {
            total_requests = n.max(0) as u64;
        }
        if let Ok((min_t, max_t)) =
            conn.query_row("SELECT MIN(end_ts), MAX(end_ts) FROM requests", [], |r| {
                Ok((r.get::<_, Option<f64>>(0)?, r.get::<_, Option<f64>>(1)?))
            })
        {
            if let (Some(a), Some(b)) = (min_t, max_t) {
                retained_days = (((b - a) / 86_400.0).ceil() as u64).max(1);
            }
        }
    }
    WarehouseStats {
        path: p.display().to_string(),
        size_bytes,
        total_requests,
        retained_days,
    }
}

pub fn vacuum_db() -> Result<(), String> {
    let conn = open_db().map_err(|e| e.to_string())?;
    conn.execute_batch("VACUUM;").map_err(|e| e.to_string())
}

pub fn export_csv(out_path: &Path) -> Result<usize, String> {
    let conn = open_db().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT provider, model, project, start_ts, end_ts, output_tokens, input_tokens,
                    cache_read_tokens, cache_write_tokens, thinking_tokens, cost_usd, cache_saved_usd
             FROM requests ORDER BY end_ts DESC",
        )
        .map_err(|e| e.to_string())?;
    let mut csv = String::from(
        "provider,model,project,start_ts,end_ts,output_tokens,input_tokens,cache_read_tokens,cache_write_tokens,thinking_tokens,cost_usd,cache_saved_usd\n",
    );
    let mut count = 0usize;
    let rows = stmt
        .query_map([], |r| {
            Ok(format!(
                "{},{},{},{:.3},{:.3},{},{},{},{},{},{:.6},{:.6}\n",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?.replace(',', "_"),
                r.get::<_, String>(2)?.replace(',', "_"),
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, f64>(10)?,
                r.get::<_, f64>(11)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for line in rows.flatten() {
        csv.push_str(&line);
        count += 1;
    }
    std::fs::write(out_path, csv).map_err(|e| e.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rec(start: f64, end: f64, out: u64) -> RequestRecord {
        RequestRecord {
            provider: ProviderId::Claude,
            start,
            end,
            first_block: Some(start + 1.0),
            output_tokens: out,
            input_tokens: 1_000,
            cache_read_tokens: 49_000,
            cache_write_tokens: 0,
            thinking_tokens: 0,
            text_chars: 1_500,
            model: "claude-sonnet-5-5".to_string(),
            session_id: "test-sess".to_string(),
            project: "test-proj".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: vec![],
        }
    }

    #[test]
    fn sqlite_schema_and_idempotent_insert_work() {
        let tmp = std::env::temp_dir().join(format!("tokpulse-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let mut conn = open_db_at(&tmp).unwrap();
        let rec = mk_rec(1_700_000_000.0, 1_700_000_010.0, 800);
        for _ in 0..2 {
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT OR IGNORE INTO requests (
                    provider, model, session_id, project, start_ts, end_ts, first_block,
                    output_tokens, input_tokens, cache_read_tokens, cache_write_tokens,
                    thinking_tokens, text_chars, tool_exec_sec, harness_sec, cost_usd, cache_saved_usd
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![
                    rec.provider.slug(),
                    rec.model,
                    rec.session_id,
                    rec.project,
                    rec.start,
                    rec.end,
                    rec.first_block,
                    rec.output_tokens as i64,
                    rec.input_tokens as i64,
                    rec.cache_read_tokens as i64,
                    rec.cache_write_tokens as i64,
                    rec.thinking_tokens as i64,
                    rec.text_chars as i64,
                    rec.tool_exec_sec,
                    rec.harness_sec,
                    rec.cost_usd(),
                    rec.cache_saved_usd(),
                ],
            )
            .unwrap();
            tx.commit().unwrap();
        }

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "duplicate insert must be ignored");
        let _ = std::fs::remove_file(&tmp);
    }
}
