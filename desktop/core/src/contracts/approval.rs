//! An approval overlays a manual net split for whole report periods only.
//! The authenticated owner chooses the payee and dates. Signing never calls this module.
use super::{Snapshot, amounts, authorize, hash, invalid, signing};
use crate::{
    Catalogue, Result, db,
    royalties::{self, Split},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) const MIGRATION: &str = r#"
CREATE TABLE royalty_approvals (
 draft TEXT PRIMARY KEY REFERENCES contract_drafts(id),
 release_id TEXT NOT NULL REFERENCES releases(id),
 payee_id TEXT NOT NULL REFERENCES payees(id),
 review TEXT NOT NULL CHECK(json_valid(review)),
 approved_at TEXT NOT NULL
) STRICT;
CREATE INDEX approval_release ON royalty_approvals(release_id);
CREATE TRIGGER approval_insert BEFORE INSERT ON royalty_approvals
WHEN EXISTS(SELECT 1 FROM royalty_approvals WHERE draft=NEW.draft)
 OR NOT EXISTS(SELECT 1 FROM contract_drafts d JOIN contract_owners o USING(label_id)
 JOIN contract_signatures s ON s.draft=d.id WHERE d.id=NEW.draft AND d.release_id=NEW.release_id
 AND o.user_id=json_extract(NEW.review,'$.owner') AND s.pdf_digest=json_extract(NEW.review,'$.pdf'))
BEGIN SELECT RAISE(ABORT,'Invalid royalty approval'); END;
CREATE TRIGGER approval_no_edit BEFORE UPDATE ON royalty_approvals
BEGIN SELECT RAISE(ABORT,'Immutable royalty approval'); END;
CREATE TRIGGER approval_no_delete BEFORE DELETE ON royalty_approvals
BEGIN SELECT RAISE(ABORT,'Immutable royalty approval'); END;
ALTER TABLE ledger ADD COLUMN approved_terms TEXT;
"#;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Review {
    owner: String,
    label: String,
    release: String,
    draft: String,
    version: i64,
    digest: String,
    pdf: String,
    trail: String,
    signatures: usize,
    payee_id: String,
    payee: String,
    start: String,
    until: String,
    currency: String,
    territory: String,
    rate: i64,
    before: Vec<Split>,
    after: Vec<Split>,
    closed: Option<String>,
}

fn until(start: &str, months: u32) -> Result<String> {
    let bad = || invalid("Choose a valid start and whole calendar months with an unambiguous end.");
    let date = db::valid_date(start).ok_or_else(bad)?;
    let index = i64::from(date.year()) * 12 + i64::from(date.month() as u8) - 1 + i64::from(months);
    if date.year() < 1 || months == 0 || index >= 120000 {
        return Err(bad());
    }
    let end = format!("{:04}-{:02}-{:02}", index / 12, index % 12 + 1, date.day());
    db::valid_date(&end).ok_or_else(bad)?;
    Ok(end)
}

impl Review {
    fn apply(&self, splits: &mut Vec<Split>) -> Result<()> {
        splits.retain(|s| s.payee_id != self.payee_id);
        splits.push(Split {
            payee_id: self.payee_id.clone(),
            payee: self.payee.clone(),
            share_ppm: self.rate,
            contract_id: Some(self.draft.clone()),
        });
        if splits
            .iter()
            .any(|s| !(1..=royalties::MICROS).contains(&s.share_ppm))
            || splits.iter().map(|s| i128::from(s.share_ppm)).sum::<i128>() > 1_000_000
        {
            return Err(invalid(
                "Approved shares must be positive and total at most 100%.",
            ));
        }
        Ok(())
    }

    // Verify the exact signature prefix the owner reviewed, even after later signatures
    // or drafts. Historical approvals do not depend on the owner's current permissions.
    fn verify(&self, c: &Catalogue) -> Result<()> {
        let bad = || invalid("Contract or signature failed verification.");
        let (raw,author):(String,String)=c.conn().query_row(
            "SELECT snapshot,author FROM contract_drafts WHERE id=? AND label_id=? AND release_id=?
             AND version=? AND digest=? AND rate_ppm=? AND advance_micros=0 AND currency=? AND territory=?
             AND term_months=json_extract(snapshot,'$.input.term_months')",
            params![self.draft,self.label,self.release,self.version,self.digest,self.rate,self.currency,self.territory],
            |r|Ok((r.get(0)?,r.get(1)?)))?;
        let snap: Snapshot = serde_json::from_str(&raw)?;
        let t = &snap.input;
        if hash(&serde_json::to_vec(&(
            author,
            &self.label,
            &self.release,
            self.version,
            &snap,
        ))?) != self.digest
            || amounts(t)? != (self.rate, 0)
            || t.currency != self.currency
            || t.territory != self.territory
            || until(&self.start, t.term_months)? != self.until
        {
            return Err(bad());
        }
        let trail = signing::trail(c, &self.draft)?;
        let reviewed = trail.get(..self.signatures).ok_or_else(bad)?;
        if hash(&serde_json::to_vec(reviewed)?) != self.trail
            || reviewed.last().is_none_or(|s| s.pdf_digest != self.pdf)
        {
            return Err(bad());
        }
        for (i, s) in reviewed.iter().enumerate() {
            let pdf:Vec<u8>=c.conn().query_row("SELECT pdf FROM contract_signatures WHERE draft=? AND sequence=?
                AND EXISTS(SELECT 1 FROM changes WHERE table_name='contract_signatures' AND row_id=? AND detail=? AND author=? AND at=?)",
                params![self.draft,i as i64+1,format!("{}:{}",self.draft,i+1),serde_json::to_string(s)?,s.account,s.signed_at],|r|r.get(0))?;
            if s.content_digest != self.digest || hash(&pdf) != s.pdf_digest {
                return Err(bad());
            }
        }
        Ok(())
    }

    pub(crate) fn provenance(&self) -> String {
        format!(
            "Contract v{} · {}% of net · {} · {} · zero advance\n{} to {} (exclusive)\nContent SHA-256 {}\nSigned PDF SHA-256 {}",
            self.version,
            royalties::format_percent(self.rate),
            self.currency,
            self.territory,
            royalties::eu(&self.start),
            royalties::eu(&self.until),
            self.digest,
            self.pdf
        )
    }
}

pub fn history(c: &Catalogue, user: &str, label: &str, release: &str) -> Result<Vec<Review>> {
    let _tx = c.conn().unchecked_transaction()?;
    authorize(c, user, label, release)?;
    load(c, release)
}

pub(crate) fn load(c: &Catalogue, release: &str) -> Result<Vec<Review>> {
    let mut stmt = c.conn().prepare(
        "SELECT a.review,a.draft,a.payee_id,
        EXISTS(SELECT 1 FROM changes WHERE table_name='royalty_approvals' AND row_id=a.draft
         AND detail=a.review AND at=a.approved_at AND author=json_extract(a.review,'$.owner'))
        FROM royalty_approvals a LEFT JOIN contract_drafts d ON d.id=a.draft
        WHERE a.release_id=?1 OR d.release_id=?1 ORDER BY a.approved_at",
    )?;
    let mut rows = stmt.query([release])?;
    let mut list = vec![];
    while let Some(row) = rows.next()? {
        let r: Review = serde_json::from_str(&row.get::<_, String>(0)?)?;
        if r.release != release
            || r.draft != row.get::<_, String>(1)?
            || r.payee_id != row.get::<_, String>(2)?
            || !row.get::<_, bool>(3)?
        {
            return Err(invalid("Royalty approval failed verification."));
        }
        r.verify(c)?;
        list.push(r);
    }
    Ok(list)
}

fn build(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
    payee: &str,
    start: &str,
) -> Result<Review> {
    let v = signing::current(c, user, label, release, digest)?;
    let pdf = v
        .signatures
        .last()
        .ok_or_else(|| invalid("A signed version is required."))?;
    let t = &v.preview.snapshot.input;
    let (rate, advance) = amounts(t)?;
    if advance != 0 {
        return Err(invalid(
            "Advance payment and recoupment cannot be verified. Only zero advances are supported.",
        ));
    }
    let until = until(start, t.term_months)?;
    let closed: Option<String> =
        c.conn()
            .query_row("SELECT max(period_end) FROM statement_periods", [], |r| {
                r.get(0)
            })?;
    if closed.as_deref().is_some_and(|end| start <= end) {
        return Err(invalid("Start after the last closed period."));
    }
    for prior in load(c, release)? {
        if prior.draft == v.id || (start < prior.until.as_str() && until > prior.start) {
            return Err(invalid(
                "Version already approved or term overlaps an approval.",
            ));
        }
    }
    let before = royalties::splits(c, release)?;
    let mut after = before.clone();
    let mut r = Review {
        owner: user.into(),
        label: label.into(),
        release: release.into(),
        draft: v.id,
        version: v.preview.version,
        digest: digest.into(),
        pdf: pdf.pdf_digest.clone(),
        trail: hash(&serde_json::to_vec(&v.signatures)?),
        signatures: v.signatures.len(),
        payee_id: payee.into(),
        payee: royalties::payee(c, payee)?.name,
        start: start.into(),
        until,
        currency: t.currency.clone(),
        territory: t.territory.clone(),
        rate,
        before,
        after: vec![],
        closed,
    };
    r.apply(&mut after)?;
    r.after = after;
    r.verify(c)?;
    Ok(r)
}

#[derive(Default)]
pub struct Pending(Option<(String, Review)>);
impl Pending {
    #[allow(clippy::too_many_arguments)]
    pub fn review(
        &mut self,
        c: &Catalogue,
        user: &str,
        label: &str,
        release: &str,
        digest: &str,
        payee: &str,
        start: &str,
    ) -> Result<(String, &Review)> {
        self.0 = None;
        let _tx = c.conn().unchecked_transaction()?;
        let r = build(c, user, label, release, digest, payee, start)?;
        let (token, review) = self.0.insert((db::new_id(), r));
        Ok((token.clone(), review))
    }
    pub fn cancel(&mut self, token: &str) {
        self.0.take_if(|(id, _)| id == token);
    }
    pub fn approve(&mut self, c: &Catalogue, user: &str, token: &str, consent: bool) -> Result<()> {
        let stale = || invalid("Review the current terms and confirm approval.");
        let (_, r) = self
            .0
            .take_if(|(id, r)| id == token && r.owner == user)
            .filter(|_| consent)
            .ok_or_else(stale)?;
        let tx = c.conn().unchecked_transaction()?;
        if build(
            c,
            user,
            &r.label,
            &r.release,
            &r.digest,
            &r.payee_id,
            &r.start,
        )? != r
        {
            return Err(stale());
        }
        let detail = serde_json::to_string(&r)?;
        let at = db::now();
        tx.execute(
            "INSERT INTO royalty_approvals VALUES(?,?,?,?,?)",
            params![r.draft, r.release, r.payee_id, detail, at],
        )?;
        tx.execute("INSERT INTO changes(at,author,table_name,row_id,op,detail) VALUES(?,?,'royalty_approvals',?,'insert',?)",params![at,user,r.draft,detail])?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) struct Allocation {
    pub split: Split,
    pub terms: Option<String>,
    // None means the entire release/currency group, preserving per-store rounding.
    pub reports: Option<Vec<String>>,
}

// Use the original report interval for both late matching and closing.
// The first five columns are shared by both queries.
pub(crate) fn report_terms(
    history: &[Review],
    release: &str,
    row: &rusqlite::Row<'_>,
) -> Result<Option<usize>> {
    let start: String = row.get(0)?;
    let end: String = row.get(1)?;
    let country: Option<String> = row.get(2)?;
    let file: String = row.get(3)?;
    let currency: String = row.get(4)?;
    let bad = |reason: &str| invalid(&format!("{file} · release {release} · {reason}"));
    if db::valid_date(&start).is_none() || db::valid_date(&end).is_none() || start > end {
        return Err(bad("Invalid report dates."));
    }
    let mut matched = None;
    for (i, r) in history.iter().enumerate() {
        if end < r.start || start >= r.until {
            continue;
        }
        if start < r.start || end >= r.until || matched.is_some() {
            return Err(bad("Supply separate reports for each contract term."));
        }
        if currency != r.currency {
            return Err(bad(&format!(
                "Currency {currency} differs from the approved {}.",
                r.currency
            )));
        }
        if r.territory != "Worldwide"
            && !r
                .territory
                .split_whitespace()
                .any(|t| country.as_ref().is_some_and(|v| t.eq_ignore_ascii_case(v)))
        {
            return Err(bad(&format!(
                "Country {} is outside the approved territory {}.",
                country.as_deref().unwrap_or("(missing)"),
                r.territory
            )));
        }
        matched = Some(i);
    }
    Ok(matched)
}

/// Resolve report dates before any store aggregation. A report spanning a boundary
/// cannot be prorated because it has no individual transaction dates.
pub(crate) fn applicable(
    c: &Catalogue,
    release: &str,
    currency: &str,
    period: &str,
) -> Result<Vec<Allocation>> {
    let splits = royalties::splits(c, release)?;
    let history = load(c, release)?;
    if history.is_empty() {
        return Ok(splits
            .into_iter()
            .map(|split| Allocation {
                split,
                terms: None,
                reports: None,
            })
            .collect());
    }
    let mut stmt = c.conn().prepare(
        "SELECT DISTINCT r.period_start,r.period_end,s.territory,r.file_name,s.currency,r.id
        FROM sales s JOIN sales_reports r ON s.report_id=r.id
        WHERE s.release_id=? AND s.currency=? AND s.royalty_period_id=?",
    )?;
    let mut rows = stmt.query(params![release, currency, period])?;
    let mut selected = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let matched = report_terms(&history, release, row)?;
        selected.insert(row.get::<_, String>(5)?, matched);
    }
    // A late report and a current report can land in the same statement.
    // Partition only the affected payee so an unrelated share never rounds twice.
    let mut groups = BTreeMap::new();
    for (report, matched) in &selected {
        let mut effective = splits.clone();
        let approved = matched.map(|i| &history[i]);
        if let Some(r) = approved {
            r.apply(&mut effective)?;
        }
        for split in effective {
            let source = approved.filter(|r| r.payee_id == split.payee_id);
            let key = (split.payee_id.clone(), source.map(|r| &r.draft));
            let (_, ids) = groups.entry(key).or_insert_with(|| {
                (
                    Allocation {
                        split,
                        terms: source.map(Review::provenance),
                        reports: None,
                    },
                    Vec::new(),
                )
            });
            ids.push(report.clone());
        }
    }
    Ok(groups
        .into_values()
        .map(|(mut allocation, ids)| {
            if ids.len() != selected.len() {
                allocation.reports = Some(ids);
            }
            allocation
        })
        .collect())
}

pub(crate) fn validate_manual(c: &Catalogue, release: &str) -> Result<()> {
    for review in load(c, release)? {
        review.apply(&mut royalties::splits(c, release)?)?;
    }
    Ok(())
}

pub fn payees(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
) -> Result<Vec<(String, String)>> {
    let _tx = c.conn().unchecked_transaction()?;
    authorize(c, user, label, release)?;
    let mut stmt = c
        .conn()
        .prepare("SELECT id,name FROM payees ORDER BY name")?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
