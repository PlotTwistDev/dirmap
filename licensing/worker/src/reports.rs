//! The admin Reports page: who owns Filescape, whose maintenance is ending, and what purchases
//! and renewals brought in, month by month. Everything comes from the licences, the maintenance
//! ledger and the activations; nothing here changes anything.
//!
//! Amounts are what Paddle reported for each transaction, summed per currency (there's no
//! conversion). Purchases before the ledger recorded amounts show as counts only.

use crate::db::{self, LicenceRow, Row};
use crate::{Ctx, Db, Net};
use filescape_licence::{DAY, Ts};
use std::collections::BTreeMap;

/// Totals for the top of the page.
#[derive(Debug, Default)]
pub struct Summary {
    /// Perpetual licences that aren't revoked.
    pub licences: i64,
    /// Distinct email addresses owning them.
    pub customers: i64,
    pub maintained: i64,
    pub lapsed: i64,
    /// Maintenance ending within 30, 60 and 90 days (each includes the shorter ones).
    pub ending: [i64; 3],
    /// Paid renewals that haven't been reversed.
    pub renewals: i64,
    /// Licences whose included first year has ended, and how many of them renewed at least once.
    pub first_year_over: i64,
    pub renewed_after_first_year: i64,
}

impl Summary {
    /// Renewed after the first year, as a whole percentage, once there's anyone to count.
    pub fn renewal_rate(&self) -> Option<i64> {
        (self.first_year_over > 0).then(|| (self.renewed_after_first_year * 100 + self.first_year_over / 2) / self.first_year_over)
    }
}

/// One month of sales.
#[derive(Debug, Default, Clone)]
pub struct Month {
    /// `YYYY-MM`
    pub month: String,
    pub purchases: i64,
    /// Purchases whose licence was revoked since (a refund or chargeback).
    pub purchases_refunded: i64,
    pub renewals: i64,
    /// Renewals taken back (a refund forced through Paddle, or a chargeback).
    pub renewals_reversed: i64,
    /// Purchase and renewal money that stayed, per currency.
    pub purchase_money: BTreeMap<String, f64>,
    pub renewal_money: BTreeMap<String, f64>,
}

/// One customer: everything registered to one email address.
#[derive(Debug, Clone)]
pub struct Customer {
    pub email: String,
    pub name: Option<String>,
    pub licences: i64,
    pub computers: i64,
    pub renewals: i64,
    /// The latest maintenance end date among their licences.
    pub until: Option<Ts>,
    pub first: Ts,
    pub last: Ts,
    /// Money that stayed, per currency.
    pub paid: BTreeMap<String, f64>,
}

/// "2.99 USD + 5.00 EUR", or "—".
pub fn money_text(m: &BTreeMap<String, f64>) -> String {
    let parts: Vec<String> = m.iter().filter(|(_, v)| **v > 0.0).map(|(c, v)| format!("{v:.2} {c}")).collect();
    if parts.is_empty() { "—".into() } else { parts.join(" + ") }
}

fn real(r: &Row, k: &str) -> f64 {
    r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

impl<D: Db, N: Net> Ctx<'_, D, N> {
    pub async fn report_summary(&self) -> Result<Summary, String> {
        let now = self.now;
        let r = self
            .db
            .first(
                "SELECT COUNT(*) AS licences, COUNT(DISTINCT email) AS customers, \
                 SUM(maintenance_until > ?1) AS maintained, SUM(maintenance_until <= ?1) AS lapsed, \
                 SUM(maintenance_until > ?1 AND maintenance_until <= ?2) AS e30, \
                 SUM(maintenance_until > ?1 AND maintenance_until <= ?3) AS e60, \
                 SUM(maintenance_until > ?1 AND maintenance_until <= ?4) AS e90 \
                 FROM licences WHERE kind = 'perpetual' AND revoked_at IS NULL",
                vec![now.into(), (now + 30 * DAY).into(), (now + 60 * DAY).into(), (now + 90 * DAY).into()],
            )
            .await?
            .unwrap_or_default();
        let n = |k: &str| db::int(&r, k).unwrap_or(0);
        let ren = self.db.first("SELECT COUNT(*) AS n FROM maintenance_grants WHERE kind = 'renewal' AND reversed_at IS NULL", vec![]).await?.unwrap_or_default();
        let fy = self
            .db
            .first(
                "SELECT COUNT(*) AS over, SUM(EXISTS (SELECT 1 FROM maintenance_grants r WHERE r.licence_id = l.id AND r.kind = 'renewal' AND r.reversed_at IS NULL)) AS renewed \
                 FROM licences l JOIN maintenance_grants p ON p.licence_id = l.id AND p.kind = 'purchase' \
                 WHERE l.kind = 'perpetual' AND l.revoked_at IS NULL AND p.until <= ?1",
                vec![now.into()],
            )
            .await?
            .unwrap_or_default();
        Ok(Summary {
            licences: n("licences"),
            customers: n("customers"),
            maintained: n("maintained"),
            lapsed: n("lapsed"),
            ending: [n("e30"), n("e60"), n("e90")],
            renewals: db::int(&ren, "n").unwrap_or(0),
            first_year_over: db::int(&fy, "over").unwrap_or(0),
            renewed_after_first_year: db::int(&fy, "renewed").unwrap_or(0),
        })
    }

    /// Perpetual licences whose maintenance ends in the next `days` days, soonest first.
    pub async fn maintenance_ending(&self, days: i64, limit: u32) -> Result<Vec<LicenceRow>, String> {
        let rows = self
            .db
            .all(
                "SELECT * FROM licences WHERE kind = 'perpetual' AND revoked_at IS NULL AND maintenance_until > ?1 AND maintenance_until <= ?2 ORDER BY maintenance_until LIMIT ?3",
                vec![self.now.into(), (self.now + days * DAY).into(), i64::from(limit).into()],
            )
            .await?;
        rows.iter().map(db::licence).collect()
    }

    /// Purchases and renewals by month, newest first, from `days` ago (a part month first).
    pub async fn sales_by_month(&self, days: i64) -> Result<Vec<Month>, String> {
        let since = self.now - days * DAY;
        let rows = self
            .db
            .all(
                "SELECT strftime('%Y-%m', g.at, 'unixepoch') AS m, g.kind AS kind, g.currency AS currency, COUNT(*) AS n, \
                 SUM(CASE WHEN g.kind = 'renewal' THEN g.reversed_at IS NOT NULL ELSE l.revoked_at IS NOT NULL END) AS undone, \
                 SUM(CASE WHEN (g.kind = 'renewal' AND g.reversed_at IS NULL) OR (g.kind = 'purchase' AND l.revoked_at IS NULL) THEN CAST(g.amount AS REAL) ELSE 0 END) AS kept \
                 FROM maintenance_grants g JOIN licences l ON l.id = g.licence_id \
                 WHERE g.kind IN ('purchase', 'renewal') AND l.kind = 'perpetual' AND g.at >= ?1 \
                 GROUP BY m, g.kind, g.currency ORDER BY m DESC",
                vec![since.into()],
            )
            .await?;
        let mut out: Vec<Month> = Vec::new();
        for r in &rows {
            let m = db::text(r, "m").unwrap_or_default();
            if out.last().is_none_or(|x| x.month != m) {
                out.push(Month { month: m, ..Month::default() });
            }
            let e = out.last_mut().unwrap();
            let (n, undone, kept) = (db::int(r, "n").unwrap_or(0), db::int(r, "undone").unwrap_or(0), real(r, "kept"));
            let cur = db::text(r, "currency");
            if db::text(r, "kind").as_deref() == Some("renewal") {
                e.renewals += n;
                e.renewals_reversed += undone;
                if let Some(c) = cur {
                    *e.renewal_money.entry(c).or_default() += kept;
                }
            } else {
                e.purchases += n;
                e.purchases_refunded += undone;
                if let Some(c) = cur {
                    *e.purchase_money.entry(c).or_default() += kept;
                }
            }
        }
        Ok(out)
    }

    /// Customers (by email address), most recent purchase first.
    pub async fn customers(&self, limit: u32) -> Result<Vec<Customer>, String> {
        let rows = self
            .db
            .all(
                "SELECT l.email AS email, MAX(l.owner) AS name, COUNT(*) AS licences, MAX(l.maintenance_until) AS until, MIN(l.issued_at) AS first, MAX(l.issued_at) AS last, \
                 (SELECT COUNT(*) FROM maintenance_grants g JOIN licences x ON x.id = g.licence_id WHERE x.email = l.email AND x.kind = 'perpetual' AND g.kind = 'renewal' AND g.reversed_at IS NULL) AS renewals, \
                 (SELECT COUNT(*) FROM activations a JOIN licences x ON x.id = a.licence_id WHERE x.email = l.email AND x.kind = 'perpetual' AND x.revoked_at IS NULL AND a.ended_at IS NULL AND a.voided_at IS NULL) AS computers \
                 FROM licences l WHERE l.kind = 'perpetual' AND l.revoked_at IS NULL AND l.email IS NOT NULL \
                 GROUP BY l.email ORDER BY last DESC LIMIT ?1",
                vec![i64::from(limit).into()],
            )
            .await?;
        let paid = self
            .db
            .all(
                "SELECT l.email AS email, g.currency AS currency, SUM(CAST(g.amount AS REAL)) AS total FROM maintenance_grants g JOIN licences l ON l.id = g.licence_id \
                 WHERE l.kind = 'perpetual' AND l.revoked_at IS NULL AND l.email IS NOT NULL AND g.currency IS NOT NULL AND g.reversed_at IS NULL AND g.kind IN ('purchase', 'renewal') \
                 GROUP BY l.email, g.currency",
                vec![],
            )
            .await?;
        let mut by_email: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
        for r in &paid {
            if let (Some(e), Some(c)) = (db::text(r, "email"), db::text(r, "currency")) {
                *by_email.entry(e).or_default().entry(c).or_default() += real(r, "total");
            }
        }
        Ok(rows
            .iter()
            .filter_map(|r| {
                let email = db::text(r, "email")?;
                Some(Customer {
                    paid: by_email.remove(&email).unwrap_or_default(),
                    name: db::text(r, "name").filter(|n| !n.trim().is_empty()),
                    licences: db::int(r, "licences").unwrap_or(0),
                    computers: db::int(r, "computers").unwrap_or(0),
                    renewals: db::int(r, "renewals").unwrap_or(0),
                    until: db::int(r, "until"),
                    first: db::int(r, "first").unwrap_or(0),
                    last: db::int(r, "last").unwrap_or(0),
                    email,
                })
            })
            .collect())
    }
}

/// A CSV field: quoted when it needs to be, and never read as a formula by a spreadsheet.
pub fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_fields_are_quoted_and_defused() {
        assert_eq!(csv_field("ada@example.com"), "ada@example.com");
        assert_eq!(csv_field("Buyer, Ada"), "\"Buyer, Ada\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("=HYPERLINK(1)"), "'=HYPERLINK(1)");
    }

    #[test]
    fn money_is_summed_per_currency() {
        let mut m = BTreeMap::new();
        assert_eq!(money_text(&m), "—");
        m.insert("USD".to_string(), 7.98);
        m.insert("EUR".to_string(), 2.5);
        assert_eq!(money_text(&m), "2.50 EUR + 7.98 USD");
    }

    #[test]
    fn renewal_rate_rounds_and_waits_for_data() {
        let mut s = Summary::default();
        assert_eq!(s.renewal_rate(), None);
        s.first_year_over = 3;
        s.renewed_after_first_year = 2;
        assert_eq!(s.renewal_rate(), Some(67));
    }
}
