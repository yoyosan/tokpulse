use crate::engine::percentile;
use crate::model::{ProviderId, RequestRecord};
use jiff::{tz::TimeZone, Timestamp, ToSpan};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const FIVE_HOURS_SECS: f64 = 5.0 * 3600.0;
const SCHEMA_VERSION: i32 = 1;

static DB_CONN: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();
static LAST_DB_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn record_db_error(msg: impl Into<String>) {
    let lock = LAST_DB_ERROR.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(msg.into());
    }
}

fn clear_db_error() {
    if let Some(lock) = LAST_DB_ERROR.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
    }
}

pub fn last_db_error() -> Option<String> {
    LAST_DB_ERROR
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.clone())
}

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

pub fn state_dir() -> PathBuf {
    let dir = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tokpulse");
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    dir
}

pub fn db_path() -> PathBuf {
    state_dir().join("history.db")
}

fn open_db_at(p: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let conn = Connection::open(p)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA cache_size = -4000;
         PRAGMA wal_autocheckpoint = 1000;",
    )?;

    let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if ver < SCHEMA_VERSION {
        let has_legacy_table: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='requests'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            > 0;
        let has_request_id: bool = if has_legacy_table {
            conn.prepare("PRAGMA table_info(requests)")
                .and_then(|mut s| {
                    let cols: Vec<String> = s
                        .query_map([], |r| r.get::<_, String>(1))?
                        .flatten()
                        .collect();
                    Ok(cols.iter().any(|c| c == "request_id"))
                })
                .unwrap_or(false)
        } else {
            false
        };

        if has_legacy_table && !has_request_id {
            // Migrate v0 -> v1: deduplicate streaming rows sharing (provider, session_id, start_ts)
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                 CREATE TABLE requests_v1 (
                     id INTEGER PRIMARY KEY,
                     provider TEXT NOT NULL,
                     model TEXT NOT NULL,
                     session_id TEXT NOT NULL,
                     request_id TEXT NOT NULL,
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
                     UNIQUE(provider, session_id, request_id)
                 );
                 INSERT OR IGNORE INTO requests_v1 (
                     provider, model, session_id, request_id, project, start_ts, end_ts, first_block,
                     output_tokens, input_tokens, cache_read_tokens, cache_write_tokens,
                     thinking_tokens, text_chars, tool_exec_sec, harness_sec, cost_usd, cache_saved_usd
                 )
                 SELECT
                     provider,
                     model,
                     session_id,
                     'ts:' || CAST(ROUND(start_ts * 1000.0) AS INTEGER),
                     project,
                     start_ts,
                     MAX(end_ts),
                     MIN(first_block),
                     MAX(output_tokens),
                     MAX(input_tokens),
                     MAX(cache_read_tokens),
                     MAX(cache_write_tokens),
                     MAX(thinking_tokens),
                     MAX(text_chars),
                     MAX(tool_exec_sec),
                     MAX(harness_sec),
                     MAX(cost_usd),
                     MAX(cache_saved_usd)
                 FROM requests
                 GROUP BY provider, session_id, CAST(ROUND(start_ts * 1000.0) AS INTEGER);
                 DROP TABLE requests;
                 ALTER TABLE requests_v1 RENAME TO requests;
                 CREATE INDEX IF NOT EXISTS idx_req_end ON requests(end_ts);
                 CREATE INDEX IF NOT EXISTS idx_req_prov_end ON requests(provider, end_ts);
                 CREATE INDEX IF NOT EXISTS idx_req_prov_start ON requests(provider, start_ts);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        } else {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS requests (
                     id INTEGER PRIMARY KEY,
                     provider TEXT NOT NULL,
                     model TEXT NOT NULL,
                     session_id TEXT NOT NULL,
                     request_id TEXT NOT NULL,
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
                     UNIQUE(provider, session_id, request_id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_req_end ON requests(end_ts);
                 CREATE INDEX IF NOT EXISTS idx_req_prov_end ON requests(provider, end_ts);
                 CREATE INDEX IF NOT EXISTS idx_req_prov_start ON requests(provider, start_ts);
                 PRAGMA user_version = 1;",
            )?;
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

fn with_db<T, F>(f: F) -> Result<T, String>
where
    F: FnOnce(&mut Connection) -> rusqlite::Result<T>,
{
    let lock = DB_CONN.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().map_err(|_| "DB mutex poisoned".to_string())?;
    if guard.is_none() {
        match open_db_at(&db_path()) {
            Ok(c) => *guard = Some(c),
            Err(e) => {
                let msg = format!("open history.db: {e}");
                record_db_error(&msg);
                return Err(msg);
            }
        }
    }
    let conn = guard.as_mut().unwrap();
    match f(conn) {
        Ok(v) => {
            clear_db_error();
            Ok(v)
        }
        Err(e) => {
            let msg = format!("SQLite error: {e}");
            record_db_error(&msg);
            // Reset cached connection on I/O or corruption errors so next call can recover.
            *guard = None;
            Err(msg)
        }
    }
}

fn compute_row_cost(
    prov: ProviderId,
    model: &str,
    in_t: u64,
    cw: u64,
    cr: u64,
    out_t: u64,
) -> (f64, f64) {
    let (ri, ro, rcw, rcr) = prov.pricing(model);
    let cost = (in_t as f64 * ri + cw as f64 * rcw + cr as f64 * rcr + out_t as f64 * ro) / 1e6;
    let saved = cr as f64 * (ri - rcr).max(0.0) / 1e6;
    (
        if cost.is_finite() { cost } else { 0.0 },
        if saved.is_finite() { saved } else { 0.0 },
    )
}

pub fn upsert_records_on(conn: &mut Connection, recs: &[RequestRecord]) -> rusqlite::Result<usize> {
    if recs.is_empty() {
        return Ok(0);
    }
    let tx = conn.transaction()?;
    let mut written = 0usize;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO requests (
                provider, model, session_id, request_id, project, start_ts, end_ts, first_block,
                output_tokens, input_tokens, cache_read_tokens, cache_write_tokens,
                thinking_tokens, text_chars, tool_exec_sec, harness_sec, cost_usd, cache_saved_usd
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
            ON CONFLICT(provider, session_id, request_id) DO UPDATE SET
                model = excluded.model,
                end_ts = MAX(requests.end_ts, excluded.end_ts),
                first_block = COALESCE(requests.first_block, excluded.first_block),
                output_tokens = MAX(requests.output_tokens, excluded.output_tokens),
                input_tokens = MAX(requests.input_tokens, excluded.input_tokens),
                cache_read_tokens = MAX(requests.cache_read_tokens, excluded.cache_read_tokens),
                cache_write_tokens = MAX(requests.cache_write_tokens, excluded.cache_write_tokens),
                thinking_tokens = MAX(requests.thinking_tokens, excluded.thinking_tokens),
                text_chars = MAX(requests.text_chars, excluded.text_chars),
                tool_exec_sec = MAX(requests.tool_exec_sec, excluded.tool_exec_sec),
                harness_sec = MAX(requests.harness_sec, excluded.harness_sec),
                cost_usd = excluded.cost_usd,
                cache_saved_usd = excluded.cache_saved_usd",
        )?;
        for r in recs {
            if !r.start.is_finite() || !r.end.is_finite() || r.end < r.start {
                continue;
            }
            let start_rounded = (r.start * 1000.0).round() / 1000.0;
            let req_id = r.stable_request_id();
            let cost = r.cost_usd();
            let saved = r.cache_saved_usd();
            stmt.execute(params![
                r.provider.slug(),
                r.model,
                r.session_id,
                req_id,
                r.project,
                start_rounded,
                r.end,
                r.first_block,
                r.output_tokens.min(i64::MAX as u64) as i64,
                r.input_tokens.min(i64::MAX as u64) as i64,
                r.cache_read_tokens.min(i64::MAX as u64) as i64,
                r.cache_write_tokens.min(i64::MAX as u64) as i64,
                r.thinking_tokens.min(i64::MAX as u64) as i64,
                r.text_chars.min(i64::MAX as u64) as i64,
                r.tool_exec_sec,
                r.harness_sec,
                if cost.is_finite() { cost } else { 0.0 },
                if saved.is_finite() { saved } else { 0.0 },
            ])?;
            written += 1;
        }
    }
    tx.commit()?;
    Ok(written)
}

pub fn upsert_records(recs: &[RequestRecord]) {
    if recs.is_empty() {
        return;
    }
    let _ = with_db(|conn| upsert_records_on(conn, recs));
}

pub fn total_request_count() -> u64 {
    with_db(|conn| {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0))?;
        Ok(count.max(0) as u64)
    })
    .unwrap_or(0)
}

pub fn checkpoint_wal() {
    let _ = with_db(|conn| conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);"));
}

pub fn load_provider_records(id: ProviderId) -> Vec<RequestRecord> {
    with_db(|conn| load_provider_records_on(conn, id)).unwrap_or_default()
}

pub fn load_provider_records_on(
    conn: &Connection,
    id: ProviderId,
) -> rusqlite::Result<Vec<RequestRecord>> {
    let mut stmt = conn.prepare(
        "SELECT model, session_id, request_id, project, start_ts, end_ts, first_block,
                output_tokens, input_tokens, cache_read_tokens, cache_write_tokens,
                thinking_tokens, text_chars, tool_exec_sec, harness_sec
         FROM requests
         WHERE provider = ?1
         ORDER BY end_ts ASC",
    )?;
    let rows = stmt.query_map(params![id.slug()], |r| {
        Ok(RequestRecord {
            provider: id,
            model: r.get(0)?,
            session_id: r.get(1)?,
            request_id: r.get(2)?,
            project: r.get(3)?,
            start: r.get(4)?,
            end: r.get(5)?,
            first_block: r.get(6)?,
            output_tokens: r.get::<_, i64>(7)?.max(0) as u64,
            input_tokens: r.get::<_, i64>(8)?.max(0) as u64,
            cache_read_tokens: r.get::<_, i64>(9)?.max(0) as u64,
            cache_write_tokens: r.get::<_, i64>(10)?.max(0) as u64,
            thinking_tokens: r.get::<_, i64>(11)?.max(0) as u64,
            text_chars: r.get::<_, i64>(12)?.max(0) as u64,
            tool_exec_sec: r.get(13)?,
            harness_sec: r.get(14)?,
            is_subagent: false,
            prev_tools: Vec::new(),
        })
    })?;
    Ok(rows.flatten().collect())
}

pub fn baselines_from_db(now: f64) -> HashMap<ProviderId, HashMap<String, f64>> {
    with_db(|conn| Ok(baselines_from_conn(conn, now))).unwrap_or_default()
}

fn baselines_from_conn(conn: &Connection, now: f64) -> HashMap<ProviderId, HashMap<String, f64>> {
    let mut out = HashMap::new();
    let cutoff = now - 7.0 * 86_400.0;
    let upper = now + 300.0;

    for id in ProviderId::ALL {
        let mut by_model: HashMap<String, Vec<f64>> = HashMap::new();
        let mut all_tps = Vec::new();
        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT model, output_tokens, (end_ts - start_ts) AS dur
             FROM requests
             WHERE provider = ?1 AND end_ts >= ?2 AND end_ts <= ?3 AND output_tokens >= 20
               AND (end_ts - start_ts) BETWEEN 0.3 AND 900.0",
        ) {
            if let Ok(rows) = stmt.query_map(params![id.slug(), cutoff, upper], |row| {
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
        if all_tps.len() >= 3 {
            if let Some(def) = percentile(&all_tps, 0.5) {
                map.insert("__default__".to_string(), def);
            }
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
    with_db(|conn| Ok(five_hour_block_overview_on(conn, now))).unwrap_or(BlockOverview {
        total_tokens: 0,
        total_cost_usd: 0.0,
        total_cache_saved_usd: 0.0,
        min_resets_in_secs: None,
        providers: vec![],
    })
}

/// Computes active 5-hour session blocks by walking forward chronologically over the
/// trailing 24 hours so blocks roll over cleanly instead of sticking near `resets 0m`.
pub fn five_hour_block_overview_on(conn: &Connection, now: f64) -> BlockOverview {
    let lookback = now - 24.0 * 3600.0;
    let upper = now + 300.0;

    let mut providers = Vec::new();
    let mut total_tokens = 0u64;
    let mut total_cost = 0.0;
    let mut total_saved = 0.0;
    let mut min_reset: Option<f64> = None;

    for id in ProviderId::ALL {
        let mut cur_start: Option<f64> = None;
        let mut reqs = 0u64;
        let mut toks = 0u64;
        let mut cost = 0.0;
        let mut saved = 0.0;
        let mut tps_xs = Vec::new();

        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT model, start_ts, end_ts, output_tokens, input_tokens, cache_read_tokens,
                    cache_write_tokens
             FROM requests
             WHERE provider = ?1 AND start_ts >= ?2 AND start_ts <= ?3
             ORDER BY start_ts ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![id.slug(), lookback, upper], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, f64>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, i64>(3)?.max(0) as u64,
                    row.get::<_, i64>(4)?.max(0) as u64,
                    row.get::<_, i64>(5)?.max(0) as u64,
                    row.get::<_, i64>(6)?.max(0) as u64,
                ))
            }) {
                for (model, st, en, out_t, in_t, cr, cw) in rows.flatten() {
                    // Start a new 5-hour block whenever this request begins at or after
                    // the previous block's 5-hour expiry.
                    match cur_start {
                        None => {
                            cur_start = Some(st);
                        }
                        Some(bs) if st >= bs + FIVE_HOURS_SECS => {
                            cur_start = Some(st);
                            reqs = 0;
                            toks = 0;
                            cost = 0.0;
                            saved = 0.0;
                            tps_xs.clear();
                        }
                        Some(_) => {}
                    }
                    let (c, sv) = compute_row_cost(id, &model, in_t, cw, cr, out_t);
                    reqs += 1;
                    toks = toks
                        .saturating_add(out_t)
                        .saturating_add(in_t)
                        .saturating_add(cr)
                        .saturating_add(cw);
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

        if let Some(bs) = cur_start {
            // Only include blocks that are still active at `now`.
            if now < bs + FIVE_HOURS_SECS && reqs > 0 {
                let resets_in = ((bs + FIVE_HOURS_SECS) - now).max(0.0);
                min_reset = Some(match min_reset {
                    Some(m) => m.min(resets_in),
                    None => resets_in,
                });
                total_tokens = total_tokens.saturating_add(toks);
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

fn local_midnight_cutoff(days: usize, now: f64) -> f64 {
    let n = days.clamp(1, 3650) as i64;
    if let Ok(ts) = Timestamp::from_second(now as i64) {
        let tz = TimeZone::system();
        let zdt = ts.to_zoned_datetime(tz);
        if let Ok(start_date) = zdt.date().checked_sub((n - 1).days()) {
            if let Ok(midnight) = start_date
                .at(0, 0, 0, 0)
                .to_zoned_datetime(TimeZone::system())
            {
                return midnight.timestamp().as_second() as f64;
            }
        }
    }
    now - (n as f64) * 86_400.0
}

pub fn daily_summary(days: usize, now: f64) -> Vec<DailyRow> {
    with_db(|conn| Ok(daily_summary_on(conn, days, now))).unwrap_or_default()
}

pub fn daily_summary_on(conn: &Connection, days: usize, now: f64) -> Vec<DailyRow> {
    let cutoff = local_midnight_cutoff(days, now);
    let upper = now + 300.0;
    let mut by_day: BTreeMap<String, DayAccum> = BTreeMap::new();

    if let Ok(mut stmt) = conn.prepare_cached(
        "SELECT provider, model, start_ts, end_ts, output_tokens, input_tokens,
                cache_read_tokens, cache_write_tokens
         FROM requests
         WHERE end_ts >= ?1 AND end_ts <= ?2",
    ) {
        if let Ok(rows) = stmt.query_map(params![cutoff, upper], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
                row.get::<_, i64>(7)?.max(0) as u64,
            ))
        }) {
            for (prov_s, model, st, en, out_t, in_t, cr, cw) in rows.flatten() {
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
                entry.cache_read = entry.cache_read.saturating_add(cr);
                entry.prompt_total = entry
                    .prompt_total
                    .saturating_add(in_t)
                    .saturating_add(cr)
                    .saturating_add(cw);
                if let Some(prov) = ProviderId::from_slug(&prov_s) {
                    let (c, sv) = compute_row_cost(prov, &model, in_t, cw, cr, out_t);
                    entry.cost_usd += c;
                    entry.cache_saved_usd += sv;
                }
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
    let _ = with_db(|conn| {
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
        Ok(())
    });
    WarehouseStats {
        path: p.display().to_string(),
        size_bytes,
        total_requests,
        retained_days,
    }
}

pub fn vacuum_db() -> Result<(), String> {
    with_db(|conn| conn.execute_batch("VACUUM;"))
}

/// RFC 4180 CSV field escaping with spreadsheet formula neutralization (`=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn csv_escape(field: &str) -> String {
    let trimmed = field.trim_start_matches(' ');
    let needs_formula_guard = matches!(
        trimmed.chars().next(),
        Some('=' | '+' | '-' | '@' | '\t' | '\r')
    );
    let guarded = if needs_formula_guard {
        format!("'{field}")
    } else {
        field.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

pub fn export_csv(out_path: &Path) -> Result<usize, String> {
    with_db(|conn| {
        export_csv_on(conn, out_path).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(e)))
        })
    })
}

fn export_csv_on(conn: &Connection, out_path: &Path) -> Result<usize, String> {
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::File::create(out_path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(out_path, std::fs::Permissions::from_mode(0o600));
    }
    let mut writer = BufWriter::new(file);
    writeln!(
        writer,
        "provider,model,project,start_ts,end_ts,output_tokens,input_tokens,cache_read_tokens,cache_write_tokens,thinking_tokens,cost_usd,cache_saved_usd"
    )
    .map_err(|e| e.to_string())?;

    let mut stmt = conn
        .prepare(
            "SELECT provider, model, project, start_ts, end_ts, output_tokens, input_tokens,
                    cache_read_tokens, cache_write_tokens, thinking_tokens
             FROM requests ORDER BY end_ts DESC",
        )
        .map_err(|e| e.to_string())?;

    let mut count = 0usize;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, i64>(5)?.max(0) as u64,
                r.get::<_, i64>(6)?.max(0) as u64,
                r.get::<_, i64>(7)?.max(0) as u64,
                r.get::<_, i64>(8)?.max(0) as u64,
                r.get::<_, i64>(9)?.max(0) as u64,
            ))
        })
        .map_err(|e| e.to_string())?;

    for row in rows.flatten() {
        let (prov_s, model, project, st, en, out_t, in_t, cr, cw, th) = row;
        let (cost, saved) = ProviderId::from_slug(&prov_s)
            .map(|p| compute_row_cost(p, &model, in_t, cw, cr, out_t))
            .unwrap_or((0.0, 0.0));
        writeln!(
            writer,
            "{},{},{},{:.3},{:.3},{},{},{},{},{},{:.6},{:.6}",
            csv_escape(&prov_s),
            csv_escape(&model),
            csv_escape(&project),
            st,
            en,
            out_t,
            in_t,
            cr,
            cw,
            th,
            cost,
            saved
        )
        .map_err(|e| e.to_string())?;
        count += 1;
    }
    writer.flush().map_err(|e| e.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rec(req_id: &str, start: f64, end: f64, out: u64) -> RequestRecord {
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
            request_id: req_id.to_string(),
            project: "test-proj".to_string(),
            is_subagent: false,
            tool_exec_sec: 0.0,
            harness_sec: 0.0,
            prev_tools: vec![],
        }
    }

    #[test]
    fn sqlite_upsert_updates_streaming_request_without_duplicating() {
        let tmp =
            std::env::temp_dir().join(format!("tokpulse-test-upsert-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let mut conn = open_db_at(&tmp).unwrap();
        // Poll 1: mid-stream Claude request with 100 output tokens at t+2s
        let r1 = mk_rec("req_abc123", 1_700_000_000.0, 1_700_000_002.0, 100);
        upsert_records_on(&mut conn, &[r1]).unwrap();
        // Poll 2: completed request with 800 output tokens at t+10s
        let r2 = mk_rec("req_abc123", 1_700_000_000.0, 1_700_000_010.0, 800);
        upsert_records_on(&mut conn, &[r2]).unwrap();

        let (count, max_out, max_end): (i64, i64, f64) = conn
            .query_row(
                "SELECT COUNT(*), MAX(output_tokens), MAX(end_ts) FROM requests",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(count, 1, "streaming update must not duplicate row");
        assert_eq!(max_out, 800, "output_tokens must update to final count");
        assert!((max_end - 1_700_000_010.0).abs() < 1e-6);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn five_hour_blocks_roll_over_cleanly_during_continuous_use() {
        let tmp =
            std::env::temp_dir().join(format!("tokpulse-test-blocks-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut conn = open_db_at(&tmp).unwrap();

        let t0 = 1_700_000_000.0;
        // Block 1: t0 .. t0+5h (requests at t0 and t0+4h)
        // Block 2: starts at t0+5h+60s (after block 1 expires!)
        let b2_start = t0 + FIVE_HOURS_SECS + 60.0;
        let recs = vec![
            mk_rec("r1", t0, t0 + 5.0, 500),
            mk_rec("r2", t0 + 4.0 * 3600.0, t0 + 4.0 * 3600.0 + 5.0, 500),
            mk_rec("r3", b2_start, b2_start + 5.0, 700),
        ];
        upsert_records_on(&mut conn, &recs).unwrap();

        let now = b2_start + 600.0; // 10 minutes into Block 2
        let ov = five_hour_block_overview_on(&conn, now);
        assert_eq!(ov.providers.len(), 1);
        let p = &ov.providers[0];
        assert_eq!(p.reqs, 1, "only Block 2 request should be counted");
        assert!(
            (p.resets_in_secs - (FIVE_HOURS_SECS - 600.0)).abs() < 2.0,
            "resets_in should be ~4h50m, got {}",
            p.resets_in_secs
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn csv_escape_neutralizes_formulas_and_quotes() {
        assert_eq!(csv_escape("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(csv_escape("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
        assert_eq!(csv_escape("a,b\"c"), "\"a,b\"\"c\"");
        assert_eq!(csv_escape("normal-model"), "normal-model");
    }

    #[test]
    fn load_provider_records_round_trips_persisted_rows() {
        let tmp =
            std::env::temp_dir().join(format!("tokpulse-test-load-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut conn = open_db_at(&tmp).unwrap();

        let r1 = mk_rec("req_load_1", 1_700_000_000.0, 1_700_000_008.0, 640);
        let r2 = mk_rec("req_load_2", 1_700_000_010.0, 1_700_000_016.0, 480);
        upsert_records_on(&mut conn, &[r1, r2]).unwrap();

        let loaded = load_provider_records_on(&conn, ProviderId::Claude).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].request_id, "req_load_1");
        assert_eq!(loaded[0].output_tokens, 640);
        assert_eq!(loaded[0].cache_read_tokens, 49_000);
        assert_eq!(loaded[0].first_block, Some(1_700_000_001.0));
        assert_eq!(loaded[1].request_id, "req_load_2");
        assert_eq!(loaded[1].text_chars, 1_500);

        let _ = std::fs::remove_file(&tmp);
    }
}
