//! Download statistics, for the admin site's Downloads pages.
//!
//! The downloads Worker (`licensing/downloads`, dl.filescape.app) writes one anonymous row per
//! download link request into its own D1 database; this reads it through [`Ctx::dl`]. Nothing
//! here is used by licensing, and every query goes to that other database, so a problem with
//! download statistics can only ever show up on these pages.
//!
//! Counts come in two strengths:
//! - **requests**: every GET of a download link that was recorded;
//! - **estimated downloads**: requests from a browser or the app (not bots, link previews,
//!   prefetches, command-line tools or internal tests) that aren't a repeat within 30 minutes or a
//!   resumed download. Still an estimate: nobody can tell from a link whether a download finished,
//!   or whether two requests were the same person.
//!
//! History from before tracking started comes from Cloudflare's R2 analytics ([`Ctx::import_history`])
//! and is kept in its own table, always shown as an estimate, never added to the counts above.

use crate::db::{self, Row, V};
use crate::{Ctx, Db, Net};
use filescape_licence::{DAY, Ts};
use std::collections::BTreeMap;

/// The SQL for an estimated real download.
pub const GENUINE: &str = "(kind IN ('download', 'update') AND repeat = 0 AND resume = 0)";

/// Columns a breakdown can be by (the only column names that ever reach SQL).
pub const DIMENSIONS: &[(&str, &str)] = &[
    ("os", "Operating system"),
    ("arch", "Architecture"),
    ("version", "Version"),
    ("channel", "Release channel"),
    ("kind", "Kind of request"),
    ("source", "Source"),
    ("campaign", "Campaign"),
    ("package", "Package"),
    ("country", "Country"),
    ("ref_host", "Referring site"),
];

/// Kinds of campaign, for the admin form and the breakdown.
pub const CHANNELS: &[(&str, &str)] = &[
    ("reddit", "Reddit"),
    ("product-hunt", "Product Hunt"),
    ("youtube", "YouTube"),
    ("linkedin", "LinkedIn"),
    ("github", "GitHub"),
    ("newsletter", "Newsletter"),
    ("directory", "Software directory"),
    ("paid", "Paid advertising"),
    ("other", "Other"),
];

/// Download files, as the downloads Worker names them, for campaign links.
pub const FILES: &[(&str, &str)] = &[("windows", "Windows installer"), ("windows-portable", "Windows portable .zip"), ("macos", "macOS"), ("linux-appimage", "Linux AppImage"), ("linux-deb", "Linux .deb"), ("linux-rpm", "Linux .rpm"), ("linux", "Linux .tar.gz")];

/// What the pages are filtered to. Days are `YYYY-MM-DD`, both included.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub from: String,
    pub to: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
    pub channel: Option<String>,
    pub source: Option<String>,
    pub country: Option<String>,
    /// A referring site (`ref_host`).
    pub site: Option<String>,
}

fn day_ok(s: &str) -> bool {
    s.len() == 10 && crate::web::parse_day(s).is_some()
}

fn value_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl Filter {
    /// From a query string; missing or odd values fall back to the last 30 days, unfiltered.
    pub fn from_query(q: &[(String, String)], now: Ts) -> Filter {
        let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
        let to = get("to").filter(|d| day_ok(d)).unwrap_or_else(|| crate::web::iso_day(now));
        let from = get("from").filter(|d| day_ok(d) && d.as_str() <= to.as_str()).unwrap_or_else(|| crate::web::iso_day(crate::web::parse_day(&to).unwrap_or(now) - 29 * DAY));
        let dim = |k: &str| get(k).filter(|v| value_ok(v));
        Filter {
            from,
            to,
            os: dim("os"),
            arch: dim("arch"),
            version: dim("version"),
            channel: dim("channel"),
            source: dim("source"),
            country: dim("country"),
            site: dim("site"),
        }
    }

    /// (column, query key, value) for each filter that narrows by a column.
    pub fn columns(&self) -> [(&'static str, &'static str, &Option<String>); 7] {
        [
            ("os", "os", &self.os),
            ("arch", "arch", &self.arch),
            ("version", "version", &self.version),
            ("channel", "channel", &self.channel),
            ("source", "source", &self.source),
            ("country", "country", &self.country),
            ("ref_host", "site", &self.site),
        ]
    }

    /// Number of days in the range.
    pub fn days(&self) -> i64 {
        match (crate::web::parse_day(&self.from), crate::web::parse_day(&self.to)) {
            (Some(a), Some(b)) => (b - a) / DAY + 1,
            _ => 1,
        }
    }

    /// The same length of time just before.
    pub fn previous(&self) -> Filter {
        let a = crate::web::parse_day(&self.from).unwrap_or(0);
        let n = self.days();
        Filter { from: crate::web::iso_day(a - n * DAY), to: crate::web::iso_day(a - DAY), ..self.clone() }
    }

    /// The query string for links that keep this filter.
    pub fn query(&self) -> String {
        let mut q = format!("from={}&to={}", self.from, self.to);
        for (_, k, v) in self.columns() {
            if let Some(v) = v {
                q.push_str(&format!("&{k}={}", crate::web::encode(v)));
            }
        }
        q
    }

    /// `WHERE` for this filter. `dates`: limit to the date range too.
    fn sql(&self, dates: bool) -> (String, Vec<V>) {
        let mut w = vec!["1 = 1".to_string()];
        let mut args: Vec<V> = Vec::new();
        if dates {
            args.push(self.from.clone().into());
            w.push(format!("day >= ?{}", args.len()));
            args.push(self.to.clone().into());
            w.push(format!("day <= ?{}", args.len()));
        }
        for (col, _, v) in self.columns() {
            if let Some(v) = v {
                args.push(v.clone().into());
                w.push(format!("{col} = ?{}", args.len()));
            }
        }
        (w.join(" AND "), args)
    }
}

/// Requests and estimated downloads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Count {
    pub requests: i64,
    pub genuine: i64,
}

/// The figures across the top of the page.
#[derive(Debug, Default)]
pub struct Overview {
    /// In the selected range.
    pub range: Count,
    pub previous: Count,
    /// Estimated downloads from the app's update notice, in the range.
    pub updates: i64,
    pub today: Count,
    pub last7: Count,
    pub last30: Count,
    pub all_time: Count,
    /// The first day anything was recorded.
    pub started: Option<String>,
}

impl Overview {
    /// Change against the previous period, in whole percent, once there's a previous period.
    pub fn growth(&self) -> Option<i64> {
        (self.previous.genuine > 0).then(|| ((self.range.genuine - self.previous.genuine) * 100 + self.previous.genuine / 2).div_euclid(self.previous.genuine))
    }
}

/// One row of a breakdown.
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub key: String,
    pub count: Count,
}

/// Estimated downloads per day and per operating system (the "over time" chart).
#[derive(Debug, Default)]
pub struct Series {
    pub days: Vec<String>,
    /// os -> one value per day
    pub by_os: BTreeMap<String, Vec<i64>>,
    pub requests: Vec<i64>,
    pub updates: Vec<i64>,
}

/// One release's downloads.
#[derive(Debug, Clone)]
pub struct ReleaseStats {
    pub version: String,
    pub released_at: Ts,
    /// When counting starts for "first 24 hours" and "first 7 days": the later of the release
    /// date and the first download recorded for this version (a release is often announced after
    /// its build date).
    pub start: Option<Ts>,
    pub total: Count,
    pub first_day: i64,
    pub first_week: i64,
    pub by_os: Vec<Slice>,
    pub by_arch: Vec<Slice>,
}

/// One month, downloads next to sales.
#[derive(Debug, Default, Clone)]
pub struct MonthRow {
    pub month: String,
    pub downloads: Count,
    pub updates: i64,
    pub purchases: i64,
    pub renewals: i64,
    pub money: BTreeMap<String, f64>,
}

/// Licensing and sales over the same range, from the licence database.
#[derive(Debug, Default)]
pub struct Commercial {
    pub purchases: i64,
    pub renewals: i64,
    /// Purchase and renewal money that stayed, per currency.
    pub money: BTreeMap<String, f64>,
    /// Activations of perpetual (Pro) licences started in the range.
    pub pro_activations: i64,
    /// Activations of temporary (evaluation) licences started in the range.
    pub evaluation_activations: i64,
}

#[derive(Debug, Clone)]
pub struct Campaign {
    pub id: String,
    pub label: String,
    pub channel: String,
    pub note: Option<String>,
    pub created_at: Ts,
    pub archived_at: Option<Ts>,
    pub count: Count,
}

/// The downloads switch (the dl_switch table, downloads migration 0003). No row: downloads are on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Switch {
    pub paused: bool,
    /// What visitors see while paused; none for the downloads Worker's standard text.
    pub message: Option<String>,
    pub changed_at: Option<Ts>,
    pub actor: Option<String>,
}

/// The longest message the switch keeps (the downloads Worker shows up to 500 characters).
pub const SWITCH_MESSAGE_MAX: usize = 500;

/// One day of estimated history.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryDay {
    pub day: String,
    pub object: String,
    pub requests: i64,
}

fn count(r: &Row) -> Count {
    Count { requests: db::int(r, "requests").unwrap_or(0), genuine: db::int(r, "genuine").unwrap_or(0) }
}

fn real(r: &Row, k: &str) -> f64 {
    r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

/// A campaign identifier: a-z, 0-9 and -, starting with a letter or digit, up to 40 characters.
pub fn campaign_id_ok(id: &str) -> bool {
    (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !id.starts_with('-')
}

/// Every day from `from` to `to`.
pub fn days_between(from: &str, to: &str) -> Vec<String> {
    let (Some(a), Some(b)) = (crate::web::parse_day(from), crate::web::parse_day(to)) else { return Vec::new() };
    (0..=((b - a) / DAY).min(3660)).map(|i| crate::web::iso_day(a + i * DAY)).collect()
}

impl<D: Db, N: Net> Ctx<'_, D, N> {
    fn dl_db(&self) -> Result<&D, String> {
        self.dl.ok_or_else(|| "The download statistics database isn't connected to the licence Worker (the DL binding in wrangler.toml).".to_string())
    }

    async fn dl_count(&self, f: &Filter, dates: bool, extra: &str) -> Result<Count, String> {
        let (w, args) = f.sql(dates);
        let sql = format!("SELECT COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine FROM dl_events WHERE {w}{extra}");
        Ok(self.dl_db()?.first(&sql, args).await?.map(|r| count(&r)).unwrap_or_default())
    }

    pub async fn dl_overview(&self, f: &Filter) -> Result<Overview, String> {
        let today = crate::web::iso_day(self.now);
        let since = |days: i64| crate::web::iso_day(self.now - (days - 1) * DAY);
        let (w, args) = f.sql(true);
        let upd = self
            .dl_db()?
            .first(&format!("SELECT COALESCE(SUM({GENUINE} AND kind = 'update'), 0) AS n FROM dl_events WHERE {w}"), args)
            .await?
            .and_then(|r| db::int(&r, "n"))
            .unwrap_or(0);
        let started = self.dl_db()?.first("SELECT MIN(day) AS d FROM dl_events", vec![]).await?.and_then(|r| db::text(&r, "d"));
        Ok(Overview {
            range: self.dl_count(f, true, "").await?,
            previous: self.dl_count(&f.previous(), true, "").await?,
            updates: upd,
            today: self.dl_count(f, false, &format!(" AND day = '{today}'")).await?,
            last7: self.dl_count(f, false, &format!(" AND day >= '{}'", since(7))).await?,
            last30: self.dl_count(f, false, &format!(" AND day >= '{}'", since(30))).await?,
            all_time: self.dl_count(f, false, "").await?,
            started,
        })
    }

    /// Counts by one of [`DIMENSIONS`], largest first. Unknown values show as "unknown".
    pub async fn dl_breakdown(&self, f: &Filter, dim: &str) -> Result<Vec<Slice>, String> {
        let Some((col, _)) = DIMENSIONS.iter().find(|(c, _)| *c == dim) else { return Err(format!("no breakdown by {dim}")) };
        let (w, args) = f.sql(true);
        let rows = self
            .dl_db()?
            .all(&format!("SELECT COALESCE({col}, 'unknown') AS k, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine FROM dl_events WHERE {w} GROUP BY k ORDER BY genuine DESC, requests DESC"), args)
            .await?;
        Ok(rows.iter().map(|r| Slice { key: db::text(r, "k").unwrap_or_default(), count: count(r) }).collect())
    }

    /// The pages on other sites that sent the most downloads (only where the site sent the page).
    pub async fn dl_pages(&self, f: &Filter, limit: i64) -> Result<Vec<(String, String, Count)>, String> {
        let (w, mut args) = f.sql(true);
        args.push(limit.into());
        let rows = self
            .dl_db()?
            .all(
                &format!(
                    "SELECT ref_host, ref_path, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine FROM dl_events WHERE {w} AND ref_path IS NOT NULL AND source = 'referral' \
                     GROUP BY ref_host, ref_path ORDER BY genuine DESC, requests DESC LIMIT ?{}",
                    args.len()
                ),
                args,
            )
            .await?;
        Ok(rows.iter().filter_map(|r| Some((db::text(r, "ref_host")?, db::text(r, "ref_path")?, count(r)))).collect())
    }

    /// The top countries for each source, for the "where from" table.
    pub async fn dl_source_countries(&self, f: &Filter) -> Result<Vec<(String, String, Count)>, String> {
        let (w, args) = f.sql(true);
        let rows = self
            .dl_db()?
            .all(
                &format!(
                    "SELECT CASE WHEN source = 'referral' THEN COALESCE(ref_host, 'referral') ELSE source END AS k, COALESCE(country, 'unknown') AS country, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine \
                     FROM dl_events WHERE {w} GROUP BY k, country ORDER BY genuine DESC, requests DESC LIMIT 500"
                ),
                args,
            )
            .await?;
        Ok(rows.iter().filter_map(|r| Some((db::text(r, "k")?, db::text(r, "country")?, count(r)))).collect())
    }

    pub async fn dl_series(&self, f: &Filter) -> Result<Series, String> {
        let (w, args) = f.sql(true);
        let rows = self
            .dl_db()?
            .all(&format!("SELECT day, os, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine, COALESCE(SUM({GENUINE} AND kind = 'update'), 0) AS updates FROM dl_events WHERE {w} GROUP BY day, os"), args)
            .await?;
        let days = days_between(&f.from, &f.to);
        let idx: BTreeMap<&str, usize> = days.iter().enumerate().map(|(i, d)| (d.as_str(), i)).collect();
        let mut s = Series { requests: vec![0; days.len()], updates: vec![0; days.len()], ..Series::default() };
        for os in ["windows", "macos", "linux"] {
            s.by_os.insert(os.into(), vec![0; days.len()]);
        }
        for r in &rows {
            let Some(&i) = db::text(r, "day").as_deref().and_then(|d| idx.get(d)) else { continue };
            let os = db::text(r, "os").unwrap_or_default();
            s.by_os.entry(os).or_insert_with(|| vec![0; days.len()])[i] += db::int(r, "genuine").unwrap_or(0);
            s.requests[i] += db::int(r, "requests").unwrap_or(0);
            s.updates[i] += db::int(r, "updates").unwrap_or(0);
        }
        s.days = days;
        Ok(s)
    }

    /// Every version downloaded, and every version in the release catalogue, newest release first.
    pub async fn dl_releases(&self) -> Result<Vec<ReleaseStats>, String> {
        let catalogue = self.catalogue(true).await?;
        let rows = self
            .dl_db()?
            .all(&format!("SELECT version, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine, MIN(at) AS first FROM dl_events WHERE version IS NOT NULL GROUP BY version"), vec![])
            .await?;
        let mut seen: BTreeMap<String, (Count, Option<Ts>)> = rows.iter().filter_map(|r| Some((db::text(r, "version")?, (count(r), db::int(r, "first"))))).collect();
        let mut out = Vec::new();
        let mut versions: Vec<(String, Ts)> = catalogue.iter().map(|e| (e.m.version.clone(), e.m.released_at)).collect();
        for (v, (_, first)) in &seen {
            if !versions.iter().any(|(x, _)| x == v) {
                versions.push((v.clone(), first.unwrap_or(0)));
            }
        }
        versions.sort_by(|a, b| b.1.cmp(&a.1));
        for (version, released_at) in versions {
            let (total, first) = seen.remove(&version).unwrap_or_default();
            let start = first.map(|f| f.max(released_at));
            let (first_day, first_week) = match start {
                Some(s) => {
                    let r = self
                        .dl_db()?
                        .first(
                            &format!("SELECT COALESCE(SUM({GENUINE} AND at < ?2), 0) AS d, COALESCE(SUM({GENUINE} AND at < ?3), 0) AS w FROM dl_events WHERE version = ?1"),
                            vec![version.clone().into(), (s + DAY).into(), (s + 7 * DAY).into()],
                        )
                        .await?
                        .unwrap_or_default();
                    (db::int(&r, "d").unwrap_or(0), db::int(&r, "w").unwrap_or(0))
                }
                None => (0, 0),
            };
            let by = |col: &'static str| {
                let v = version.clone();
                async move {
                    let rows = self.dl_db()?.all(&format!("SELECT {col} AS k, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine FROM dl_events WHERE version = ?1 GROUP BY k ORDER BY genuine DESC"), vec![v.into()]).await?;
                    Ok::<_, String>(rows.iter().map(|r| Slice { key: db::text(r, "k").unwrap_or_default(), count: count(r) }).collect::<Vec<_>>())
                }
            };
            let (by_os, by_arch) = if total.requests > 0 { (by("os").await?, by("arch").await?) } else { (Vec::new(), Vec::new()) };
            out.push(ReleaseStats { version, released_at, start, total, first_day, first_week, by_os, by_arch });
        }
        Ok(out)
    }

    /// Cumulative estimated downloads of `version`, per day since it started, for up to `days`
    /// days (fewer when it started less than `days` ago).
    pub async fn dl_release_curve(&self, r: &ReleaseStats, days: i64) -> Result<Vec<i64>, String> {
        let Some(start) = r.start else { return Ok(vec![0; days as usize]) };
        let rows = self
            .dl_db()?
            .all(&format!("SELECT (at - ?2) / 86400 AS d, COALESCE(SUM({GENUINE}), 0) AS n FROM dl_events WHERE version = ?1 AND at >= ?2 AND at < ?3 GROUP BY d"), vec![r.version.clone().into(), start.into(), (start + days * DAY).into()])
            .await?;
        let mut per = vec![0i64; days as usize];
        for row in &rows {
            if let Some(d) = db::int(row, "d").filter(|d| (0..days).contains(d)) {
                per[d as usize] += db::int(row, "n").unwrap_or(0);
            }
        }
        // Only up to today: a release a few days old has no later days yet.
        let elapsed = ((self.now - start).div_euclid(DAY) + 1).clamp(0, days) as usize;
        let mut acc = 0;
        Ok(per
            .into_iter()
            .take(elapsed)
            .map(|n| {
                acc += n;
                acc
            })
            .collect())
    }

    /// Purchases, renewals, money and activations in the filter's date range (licence database;
    /// only counts, nothing joined to downloads).
    pub async fn dl_commercial(&self, f: &Filter) -> Result<Commercial, String> {
        let (Some(a), Some(b)) = (crate::web::parse_day(&f.from), crate::web::parse_day(&f.to)) else { return Ok(Commercial::default()) };
        let (a, b) = (a, b + DAY);
        let rows = self
            .db
            .all(
                "SELECT g.kind AS kind, g.currency AS currency, COUNT(*) AS n, \
                 SUM(CASE WHEN (g.kind = 'renewal' AND g.reversed_at IS NULL) OR (g.kind = 'purchase' AND l.revoked_at IS NULL) THEN CAST(g.amount AS REAL) ELSE 0 END) AS kept, \
                 SUM(CASE WHEN g.kind = 'renewal' THEN g.reversed_at IS NULL ELSE l.revoked_at IS NULL END) AS stayed \
                 FROM maintenance_grants g JOIN licences l ON l.id = g.licence_id \
                 WHERE g.kind IN ('purchase', 'renewal') AND l.kind = 'perpetual' AND g.at >= ?1 AND g.at < ?2 GROUP BY g.kind, g.currency",
                vec![a.into(), b.into()],
            )
            .await?;
        let mut c = Commercial::default();
        for r in &rows {
            let n = db::int(r, "stayed").unwrap_or(0);
            if db::text(r, "kind").as_deref() == Some("renewal") {
                c.renewals += n;
            } else {
                c.purchases += n;
            }
            if let Some(cur) = db::text(r, "currency") {
                *c.money.entry(cur).or_default() += real(r, "kept");
            }
        }
        let act = self
            .db
            .first(
                "SELECT COALESCE(SUM(l.kind = 'perpetual'), 0) AS pro, COALESCE(SUM(l.kind = 'temporary'), 0) AS eval FROM activations a JOIN licences l ON l.id = a.licence_id WHERE a.created_at >= ?1 AND a.created_at < ?2 AND a.counted = 1",
                vec![a.into(), b.into()],
            )
            .await?
            .unwrap_or_default();
        c.pro_activations = db::int(&act, "pro").unwrap_or(0);
        c.evaluation_activations = db::int(&act, "eval").unwrap_or(0);
        Ok(c)
    }

    /// The last `n` months, newest first: downloads next to purchases, renewals and money.
    pub async fn dl_months(&self, n: i64) -> Result<Vec<MonthRow>, String> {
        let since = crate::web::iso_day(self.now - n * 31 * DAY);
        let since = format!("{}-01", &since[..7]);
        let rows = self
            .dl_db()?
            .all(&format!("SELECT substr(day, 1, 7) AS m, COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS genuine, COALESCE(SUM({GENUINE} AND kind = 'update'), 0) AS updates FROM dl_events WHERE day >= ?1 GROUP BY m"), vec![since.clone().into()])
            .await?;
        let mut months: BTreeMap<String, MonthRow> = BTreeMap::new();
        for r in &rows {
            let m = db::text(r, "m").unwrap_or_default();
            months.insert(m.clone(), MonthRow { month: m, downloads: count(r), updates: db::int(r, "updates").unwrap_or(0), ..MonthRow::default() });
        }
        let since_ts = crate::web::parse_day(&since).unwrap_or(0);
        for s in self.sales_by_month(self.now - since_ts + DAY).await? {
            if s.month.as_str() < &since[..7] {
                continue;
            }
            let e = months.entry(s.month.clone()).or_insert_with(|| MonthRow { month: s.month.clone(), ..MonthRow::default() });
            e.purchases = s.purchases - s.purchases_refunded;
            e.renewals = s.renewals - s.renewals_reversed;
            for (c, v) in s.purchase_money.iter().chain(s.renewal_money.iter()) {
                *e.money.entry(c.clone()).or_default() += v;
            }
        }
        Ok(months.into_values().rev().collect())
    }

    /// Rows for the CSV or JSON export: one per period and combination of the dimensions.
    /// `group` is day, week (starting Monday) or month.
    pub async fn dl_export(&self, f: &Filter, group: &str) -> Result<Vec<Row>, String> {
        let period = match group {
            "week" => "date(day, '-' || ((CAST(strftime('%w', day) AS INTEGER) + 6) % 7) || ' days')",
            "month" => "substr(day, 1, 7)",
            _ => "day",
        };
        let (w, args) = f.sql(true);
        self.dl_db()?
            .all(
                &format!(
                    "SELECT {period} AS period, os, arch, package, COALESCE(version, '') AS version, channel, source, COALESCE(campaign, '') AS campaign, kind, \
                     COALESCE(country, '') AS country, COALESCE(ref_host, '') AS ref_host, COALESCE(ref_path, '') AS ref_path, \
                     COUNT(*) AS requests, COALESCE(SUM({GENUINE}), 0) AS estimated_downloads FROM dl_events WHERE {w} \
                     GROUP BY period, os, arch, package, version, channel, source, campaign, kind, country, ref_host, ref_path ORDER BY period, os, arch, version, kind"
                ),
                args,
            )
            .await
    }

    /// Filter choices that exist in the data: versions, architectures, channels.
    pub async fn dl_choices(&self, col: &str) -> Result<Vec<String>, String> {
        if !["version", "arch", "channel", "os"].contains(&col) {
            return Ok(Vec::new());
        }
        let rows = self.dl_db()?.all(&format!("SELECT DISTINCT {col} AS v FROM dl_events WHERE {col} IS NOT NULL ORDER BY v DESC LIMIT 100"), vec![]).await?;
        Ok(rows.iter().filter_map(|r| db::text(r, "v")).collect())
    }

    pub async fn dl_campaigns(&self) -> Result<Vec<Campaign>, String> {
        let rows = self
            .dl_db()?
            .all(
                &format!(
                    "SELECT c.*, (SELECT COUNT(*) FROM dl_events e WHERE e.campaign = c.id) AS requests, (SELECT COALESCE(SUM({GENUINE}), 0) FROM dl_events e WHERE e.campaign = c.id) AS genuine \
                     FROM dl_campaigns c ORDER BY c.archived_at IS NOT NULL, c.created_at DESC"
                ),
                vec![],
            )
            .await?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                Some(Campaign {
                    id: db::text(r, "id")?,
                    label: db::text(r, "label").unwrap_or_default(),
                    channel: db::text(r, "channel").unwrap_or_default(),
                    note: db::text(r, "note").filter(|n| !n.is_empty()),
                    created_at: db::int(r, "created_at").unwrap_or(0),
                    archived_at: db::int(r, "archived_at"),
                    count: count(r),
                })
            })
            .collect())
    }

    /// Adds a campaign. Errors are for the person filling in the form.
    pub async fn dl_add_campaign(&self, id: &str, label: &str, channel: &str, note: &str, actor: &str) -> Result<Result<(), String>, String> {
        if !campaign_id_ok(id) {
            return Ok(Err("The identifier can only have lower-case letters, digits and dashes (up to 40), for example reddit-launch.".into()));
        }
        if label.trim().is_empty() || label.len() > 100 || note.len() > 500 {
            return Ok(Err("Give the campaign a name (up to 100 characters).".into()));
        }
        if !CHANNELS.iter().any(|(c, _)| *c == channel) {
            return Ok(Err("Pick where the campaign runs.".into()));
        }
        let n = self
            .dl_db()?
            .run(
                "INSERT INTO dl_campaigns (id, label, channel, note, created_at, actor) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(id) DO NOTHING",
                vec![id.into(), label.trim().into(), channel.into(), note.trim().into(), self.now.into(), actor.into()],
            )
            .await?;
        Ok(if n == 1 { Ok(()) } else { Err(format!("There's already a campaign {id}.")) })
    }

    /// Stops (or starts again) counting a campaign. Its past downloads stay.
    pub async fn dl_archive_campaign(&self, id: &str, archived: bool) -> Result<bool, String> {
        let at: V = if archived { self.now.into() } else { V::Null };
        Ok(self.dl_db()?.run("UPDATE dl_campaigns SET archived_at = ?1 WHERE id = ?2", vec![at, id.into()]).await? == 1)
    }

    /// Whether downloads are paused. An error when the database or migration 0003 is missing.
    pub async fn dl_switch(&self) -> Result<Switch, String> {
        let row = self.dl_db()?.first("SELECT paused, message, changed_at, actor FROM dl_switch WHERE id = 1", vec![]).await.map_err(|e| {
            if e.contains("no such table") { "The downloads switch needs downloads migration 0003 (SETUP.md step 9b: wrangler d1 migrations apply filescape-downloads --remote).".to_string() } else { e }
        })?;
        Ok(row
            .map(|r| Switch {
                paused: db::int(&r, "paused").unwrap_or(0) != 0,
                message: db::text(&r, "message").filter(|m| !m.trim().is_empty()),
                changed_at: db::int(&r, "changed_at"),
                actor: db::text(&r, "actor"),
            })
            .unwrap_or_default())
    }

    /// Pauses downloads, or turns them back on, with the message visitors see while paused. The
    /// time and admin are only updated when it's actually turned on or off.
    pub async fn dl_set_switch(&self, paused: bool, message: &str, actor: &str) -> Result<(), String> {
        let message = message.trim();
        let message: V = if message.is_empty() { V::Null } else { message.chars().take(SWITCH_MESSAGE_MAX).collect::<String>().into() };
        self.dl_db()?
            .run(
                "INSERT INTO dl_switch (id, paused, message, changed_at, actor) VALUES (1, ?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET message = excluded.message, \
                 changed_at = CASE WHEN paused = excluded.paused THEN changed_at ELSE excluded.changed_at END, \
                 actor = CASE WHEN paused = excluded.paused THEN actor ELSE excluded.actor END, paused = excluded.paused",
                vec![(paused as i64).into(), message, self.now.into(), actor.into()],
            )
            .await?;
        Ok(())
    }

    pub async fn dl_history(&self) -> Result<Vec<HistoryDay>, String> {
        let rows = self.dl_db()?.all("SELECT day, object, requests FROM dl_history ORDER BY day DESC, object", vec![]).await?;
        Ok(rows.iter().filter_map(|r| Some(HistoryDay { day: db::text(r, "day")?, object: db::text(r, "object")?, requests: db::int(r, "requests").unwrap_or(0) })).collect())
    }

    /// Saves days of estimated history (from [`parse_r2_analytics`]). A day already imported is
    /// replaced by the newer figure (Cloudflare's numbers for a day can still settle).
    pub async fn dl_save_history(&self, days: &[HistoryDay]) -> Result<usize, String> {
        let db = self.dl_db()?;
        for chunk in days.chunks(50) {
            let stmts = chunk
                .iter()
                .map(|d| {
                    (
                        "INSERT INTO dl_history (day, object, requests, imported_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(day, object) DO UPDATE SET requests = excluded.requests, imported_at = excluded.imported_at",
                        vec![d.day.clone().into(), d.object.clone().into(), d.requests.into(), self.now.into()],
                    )
                })
                .collect();
            db.batch(stmts).await?;
        }
        Ok(days.len())
    }

    /// Asks Cloudflare's GraphQL Analytics API for the last 31 days of R2 reads of the downloads
    /// bucket and keeps them as estimated history. Returns how many object-days were saved.
    pub async fn import_history(&self) -> Result<usize, String> {
        let a = self.cfg.analytics.as_ref().ok_or("Set CF_ACCOUNT_ID and the CF_ANALYTICS_TOKEN secret to import from Cloudflare.")?;
        self.dl_db()?;
        // Whole days only: from midnight 30 days ago up to now (Cloudflare keeps 31 days).
        let start = (self.now / DAY - 30) * DAY;
        let body = serde_json::json!({ "query": R2_QUERY, "variables": { "accountTag": a.account_id, "bucketName": a.bucket, "start": rfc3339(start), "end": rfc3339(self.now) } }).to_string();
        let (status, text) = self
            .net
            .send("POST", "https://api.cloudflare.com/client/v4/graphql", &[("authorization", format!("Bearer {}", a.token)), ("content-type", "application/json".into())], Some(body))
            .await?;
        if status != 200 {
            return Err(format!("Cloudflare answered {status}: {}", text.chars().take(300).collect::<String>()));
        }
        let days = parse_r2_analytics(&text)?;
        self.dl_save_history(&days).await
    }
}

/// R2 operations on one bucket, by object and time. Grouped by `datetime` rather than by day so
/// the query only uses the fields the R2 analytics documentation lists; the days are added up here.
pub const R2_QUERY: &str = "query FilescapeDownloads($accountTag: string!, $bucketName: string!, $start: Time!, $end: Time!) { viewer { accounts(filter: { accountTag: $accountTag }) { r2OperationsAdaptiveGroups(limit: 10000, filter: { bucketName: $bucketName, datetime_geq: $start, datetime_leq: $end }) { sum { requests } dimensions { datetime objectName actionType responseStatusCode } } } } }";

fn rfc3339(t: Ts) -> String {
    let secs = t.rem_euclid(DAY);
    format!("{}T{:02}:{:02}:{:02}Z", crate::web::iso_day(t), secs / 3600, secs / 60 % 60, secs % 60)
}

/// Whole successful reads (GetObject with 200) of download files, per object per day, from a
/// GraphQL answer. Partial reads (206, a resumed or chunked download), HEADs, 304s and uploads are
/// left out, so the figures are closer to whole downloads; they're still sampled estimates.
pub fn parse_r2_analytics(text: &str) -> Result<Vec<HistoryDay>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| "That isn't a JSON answer from Cloudflare's GraphQL API.".to_string())?;
    if let Some(errs) = v.get("errors").and_then(|e| e.as_array()).filter(|e| !e.is_empty()) {
        let msg: Vec<String> = errs.iter().filter_map(|e| e.get("message").and_then(|m| m.as_str()).map(String::from)).collect();
        return Err(format!("Cloudflare said: {}", msg.join("; ")));
    }
    let groups = v
        .pointer("/data/viewer/accounts/0/r2OperationsAdaptiveGroups")
        .and_then(|g| g.as_array())
        .ok_or("The answer has no r2OperationsAdaptiveGroups (check the account ID and that the token has Account Analytics: Read).")?;
    let mut by: BTreeMap<(String, String), i64> = BTreeMap::new();
    for g in groups {
        let d = &g["dimensions"];
        let action = d["actionType"].as_str().unwrap_or("");
        let status = d["responseStatusCode"].as_i64().or_else(|| d["responseStatusCode"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
        let object = d["objectName"].as_str().unwrap_or("");
        let when = d["datetime"].as_str().or_else(|| d["date"].as_str()).unwrap_or("");
        if action != "GetObject" || status != 200 || when.len() < 10 || !is_download_object(object) {
            continue;
        }
        *by.entry((when[..10].to_string(), object.to_string())).or_default() += g["sum"]["requests"].as_i64().unwrap_or(0);
    }
    Ok(by.into_iter().map(|((day, object), requests)| HistoryDay { day, object, requests }).collect())
}

/// `latest/<file>` or `<version>/<file>` for one of the download files (not checksums or stray
/// uploads).
pub fn is_download_object(o: &str) -> bool {
    let Some((dir, file)) = o.split_once('/') else { return false };
    let file_ok = FILES.iter().any(|(f, _)| *f == file) || file == "windows-arm64" || file == "linux-arm64-appimage";
    file_ok && (dir == "latest" || (dir.chars().next().is_some_and(|c| c.is_ascii_digit()) && dir.len() <= 30 && dir.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_fall_back_and_only_take_plain_values() {
        let now = crate::web::parse_day("2026-11-29").unwrap() + 3600;
        let q = |s: &str| crate::web::parse_form(s);
        let f = Filter::from_query(&q(""), now);
        assert_eq!((f.from.as_str(), f.to.as_str(), f.days()), ("2026-10-31", "2026-11-29", 30));
        let f = Filter::from_query(&q("from=2026-11-01&to=2026-11-07&os=macos&version=0.3.0&arch=x64'%20OR%201=1"), now);
        assert_eq!((f.days(), f.os.as_deref(), f.version.as_deref(), f.arch.as_deref()), (7, Some("macos"), Some("0.3.0"), None));
        let p = f.previous();
        assert_eq!((p.from.as_str(), p.to.as_str()), ("2026-10-25", "2026-10-31"));
        // to before from: from falls back.
        let f = Filter::from_query(&q("from=2026-12-01&to=2026-11-07"), now);
        assert_eq!(f.from, "2026-10-09");
    }

    #[test]
    fn campaign_ids() {
        assert!(campaign_id_ok("reddit-launch"));
        assert!(campaign_id_ok("ph2026"));
        for bad in ["", "-x", "Reddit", "a b", "a_b", &"x".repeat(41)] {
            assert!(!campaign_id_ok(bad), "{bad}");
        }
    }

    #[test]
    fn r2_analytics_keeps_whole_downloads_per_day() {
        let text = r#"{"data":{"viewer":{"accounts":[{"r2OperationsAdaptiveGroups":[
          {"sum":{"requests":3},"dimensions":{"datetime":"2026-11-28T10:00:01Z","objectName":"latest/macos","actionType":"GetObject","responseStatusCode":200}},
          {"sum":{"requests":2},"dimensions":{"datetime":"2026-11-28T22:10:00Z","objectName":"latest/macos","actionType":"GetObject","responseStatusCode":200}},
          {"sum":{"requests":9},"dimensions":{"datetime":"2026-11-28T22:10:00Z","objectName":"latest/macos","actionType":"GetObject","responseStatusCode":206}},
          {"sum":{"requests":4},"dimensions":{"datetime":"2026-11-28T22:10:00Z","objectName":"latest/macos","actionType":"HeadObject","responseStatusCode":200}},
          {"sum":{"requests":1},"dimensions":{"datetime":"2026-11-28T22:10:00Z","objectName":"latest/macos","actionType":"PutObject","responseStatusCode":200}},
          {"sum":{"requests":5},"dimensions":{"datetime":"2026-11-29T01:00:00Z","objectName":"0.3.0/windows","actionType":"GetObject","responseStatusCode":200}},
          {"sum":{"requests":7},"dimensions":{"datetime":"2026-11-29T01:00:00Z","objectName":"latest/Filescape-macos.dmg","actionType":"GetObject","responseStatusCode":200}}
        ]}]}}}"#;
        let d = parse_r2_analytics(text).unwrap();
        assert_eq!(
            d,
            vec![
                HistoryDay { day: "2026-11-28".into(), object: "latest/macos".into(), requests: 5 },
                HistoryDay { day: "2026-11-29".into(), object: "0.3.0/windows".into(), requests: 5 },
            ]
        );
        assert!(parse_r2_analytics(r#"{"data":null,"errors":[{"message":"not authorized"}]}"#).unwrap_err().contains("not authorized"));
        assert!(parse_r2_analytics("<html>").is_err());
    }

    #[test]
    fn times_for_cloudflare() {
        assert_eq!(rfc3339(1_795_392_000 + 3 * 3600 + 61), "2026-11-23T03:01:01Z");
    }
}
