//! An owner checks external records against an already issued advance. This
//! module only reads the ledger. Statements already carry the entire balance.
use super::{fixed, hash, invalid};
use crate::{Catalogue, Result};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub entry: String,
    pub payment_ref: String,
    pub history_ref: String,
    pub paid: String,
    pub recouped: String,
    pub remaining: String,
    pub through: String,
}

impl Evidence {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check(
        &self,
        c: &Catalogue,
        release: &str,
        payee: &str,
        currency: &str,
        advance: i64,
        pending: bool,
    ) -> Result<String> {
        let bad = || {
            invalid(
                "Verify the issued release advance, payment and complete recoupment history through the last close.",
            )
        };
        let amount = |s: &str| fixed(s, 6).ok_or_else(bad);
        if advance <= 0
            || amount(&self.paid)? != advance
            || amount(&self.recouped)?.checked_add(amount(&self.remaining)?) != Some(advance)
            || [&self.payment_ref, &self.history_ref].iter().any(|s| {
                s.trim().is_empty()
                    || s.trim() != s.as_str()
                    || s.len() > 256
                    || s.chars().any(char::is_control)
            })
        {
            return Err(bad());
        }
        let first: String = c
            .conn()
            .query_row(
                "SELECT p.period_end FROM ledger l JOIN statements s ON s.id=l.statement_id
             JOIN statement_periods p ON p.id=s.royalty_period_id
             WHERE l.id=? AND l.release_id=? AND l.payee_id=? AND l.currency=? AND l.kind='advance'
             AND l.amount_micros=? AND s.payee_id=l.payee_id AND s.currency=l.currency
             AND s.opening_micros=0 AND p.period_end<=?",
                params![self.entry, release, payee, currency, -advance, self.through],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(bad)?;
        // A pooled balance with unrelated charges or earnings does not prove
        // how much of this specific advance was recouped.
        let mut stmt=c.conn().prepare(
            "SELECT l.id,l.kind,l.amount_micros,l.on_date,l.release_id,l.note,s.id,s.closing_micros,p.period_end
             FROM ledger l LEFT JOIN statements s ON s.id=l.statement_id AND s.payee_id=l.payee_id AND s.currency=l.currency
             LEFT JOIN statement_periods p ON p.id=s.royalty_period_id
             WHERE l.payee_id=? AND l.currency=? AND (p.period_end BETWEEN ? AND ? OR (? AND p.period_end IS NULL))
             ORDER BY p.period_end,l.id")?;
        let mut rows = stmt.query(params![payee, currency, first, self.through, pending])?;
        let mut history = Vec::new();
        let mut balance = 0i128;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let kind: String = row.get(1)?;
            let value: i64 = row.get(2)?;
            if row.get::<_, Option<String>>(4)?.as_deref() != Some(release)
                || (id != self.entry && kind != "royalty")
                || row.get::<_, Option<String>>(6)?.is_none()
            {
                return Err(bad());
            }
            balance += i128::from(value);
            history.push((
                id,
                kind,
                value,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, String>(8)?,
            ));
        }
        if history.last().is_none_or(|r| i128::from(r.6) != balance)
            || balance.min(0) != -i128::from(amount(&self.remaining)?)
        {
            return Err(bad());
        }
        Ok(hash(&serde_json::to_vec(&history)?))
    }
}
