//! An approval overlays a manual net split for whole report periods only.
//! The authenticated owner chooses the payee and dates. Signing never calls this module.
pub use super::evidence::Evidence;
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
    evidence: Option<Evidence>,
    history_digest: Option<String>,
    supersedes: Option<String>,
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
    // load() verifies each signed predecessor and its scope in order. Follow
    // decreasing versions even when the first term has already expired.
    fn original<'a>(&'a self, history: &'a [Review]) -> Option<&'a Review> {
        let mut current = self;
        while let Some(parent) = &current.supersedes {
            current = history
                .iter()
                .find(|r| &r.digest == parent && r.version < current.version)?;
        }
        Some(current)
    }

    fn validate_overlap(&self, history: &[Review]) -> Result<()> {
        let overlaps: Vec<_> = history
            .iter()
            .filter(|r| self.start < r.until && self.until > r.start)
            .collect();
        match (overlaps.as_slice(), &self.supersedes) {
            ([], None) => Ok(()),
            ([prior], Some(target))
                if target == &prior.digest
                    && self.version > prior.version
                    && self.start >= prior.start
                    && self.payee_id == prior.payee_id
                    && self.currency == prior.currency
                    && self.territory == prior.territory
                    && self.label == prior.label =>
            {
                Ok(())
            }
            _ => Err(invalid(
                "Term overlaps or amendment scope is ambiguous. Sign an amendment identifying one earlier approval for this payee, currency and territory.",
            )),
        }
    }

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
        let advance = match &self.evidence {
            None if self.history_digest.is_none() => 0,
            Some(e) if Some(&e.through) == self.closed.as_ref() => {
                let paid = super::fixed(&e.paid, 6).ok_or_else(bad)?;
                if Some(e.check(
                    c,
                    &self.release,
                    &self.payee_id,
                    &self.currency,
                    paid,
                    false,
                )?) != self.history_digest
                {
                    return Err(bad());
                }
                paid
            }
            _ => return Err(bad()),
        };
        let (raw,author):(String,String)=c.conn().query_row(
            "SELECT snapshot,author FROM contract_drafts WHERE id=? AND label_id=? AND release_id=?
             AND version=? AND digest=? AND rate_ppm=? AND advance_micros=? AND currency=? AND territory=?
             AND term_months=json_extract(snapshot,'$.input.term_months')",
            params![self.draft,self.label,self.release,self.version,self.digest,self.rate,advance,self.currency,self.territory],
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
            || amounts(t)? != (self.rate, advance)
            || t.currency != self.currency
            || t.territory != self.territory
            || until(&self.start, t.term_months)? != self.until
        {
            return Err(bad());
        }
        if let Some(target) = &self.supersedes {
            let clause = format!("Supersedes SHA-256 {target} from {}", self.start);
            if !t.template.lines().any(|line| line == clause)
                || !snap.lines.iter().any(|line| line.text == clause)
            {
                return Err(bad());
            }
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
        let advance = self.evidence.as_ref().map_or_else(
            || "zero advance".to_owned(),
            |e| {
                format!(
                    "Advance paid {} {} · recouped {} · remaining {} as of {} (already in ledger)",
                    e.paid,
                    self.currency,
                    e.recouped,
                    e.remaining,
                    royalties::eu(&e.through)
                )
            },
        );
        let amendment = self
            .supersedes
            .as_ref()
            .map_or_else(String::new, |d| format!("\nSupersedes SHA-256 {d}"));
        format!(
            "Contract v{} · {}% of net · {} · {} · {advance}{amendment}\n{} to {} (exclusive)\nContent SHA-256 {}\nSigned PDF SHA-256 {}",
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
        WHERE a.release_id=?1 OR d.release_id=?1 ORDER BY a.rowid",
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
        r.validate_overlap(&list)?;
        list.push(r);
    }
    Ok(list)
}

#[allow(clippy::too_many_arguments)]
fn build(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
    payee: &str,
    start: &str,
    evidence: Option<Evidence>,
) -> Result<Review> {
    let v = signing::current(c, user, label, release, digest)?;
    let pdf = v
        .signatures
        .last()
        .ok_or_else(|| invalid("A signed version is required."))?;
    let t = &v.preview.snapshot.input;
    let (rate, advance) = amounts(t)?;
    if (advance > 0) != evidence.is_some() {
        return Err(invalid(
            "Verify advance payment and recoupment history for a nonzero advance only.",
        ));
    }
    let mut clauses = t.template.lines().filter(|l| {
        l.trim_start()
            .to_ascii_lowercase()
            .starts_with("supersedes sha-256")
    });
    let supersedes = clauses
        .next()
        .map(|line| {
            line.strip_prefix("Supersedes SHA-256 ")
                .and_then(|s| s.strip_suffix(&format!(" from {start}")))
                .filter(|_| clauses.next().is_none())
                .map(str::to_owned)
                .ok_or_else(|| invalid("Check the signed supersession reference and start date."))
        })
        .transpose()?;
    let until = until(start, t.term_months)?;
    let closed: Option<String> =
        c.conn()
            .query_row("SELECT max(period_end) FROM scoped_periods", [], |r| {
                r.get(0)
            })?;
    if closed.as_deref().is_some_and(|end| start <= end) {
        return Err(invalid("Start after the last closed period."));
    }
    let history = load(c, release)?;
    if history.iter().any(|r| r.draft == v.id) {
        return Err(invalid("Version already approved."));
    }
    if supersedes.is_some() && evidence.is_some() {
        return Err(invalid(
            "An amendment carries the existing balance. Enter zero new advance.",
        ));
    }
    let history_digest = if let Some(e) = &evidence {
        royalties::require_recoupment(c, release)?;
        if closed.as_ref()!=Some(&e.through) || c.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM royalty_approvals WHERE json_extract(review,'$.evidence.entry')=?
             OR json_extract(review,'$.evidence.payment_ref')=?)",params![e.entry,e.payment_ref],|r|r.get::<_,bool>(0))? {
            return Err(invalid("Stale or already linked advance evidence."));
        }
        Some(e.check(c, release, payee, &t.currency, advance, true)?)
    } else {
        None
    };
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
        evidence,
        history_digest,
        supersedes,
    };
    r.validate_overlap(&history)?;
    if let Some(target) = &r.supersedes {
        history
            .iter()
            .find(|p| &p.digest == target)
            .unwrap()
            .apply(&mut r.before)?;
    }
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
        self.review_with_evidence(c, user, label, release, digest, payee, start, None)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn review_with_evidence(
        &mut self,
        c: &Catalogue,
        user: &str,
        label: &str,
        release: &str,
        digest: &str,
        payee: &str,
        start: &str,
        evidence: Option<Evidence>,
    ) -> Result<(String, &Review)> {
        self.0 = None;
        let _tx = c.conn().unchecked_transaction()?;
        let r = build(c, user, label, release, digest, payee, start, evidence)?;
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
            r.evidence.clone(),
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

// A pre-upgrade close may have pooled earnings after owner review.
// The reviewed prefix is already checked by load(). Require every subsequent
// issued royalty to identify the original verified approval or its amendment.
pub(crate) fn check_carry(
    c: &Catalogue,
    release: &str,
    payee: &str,
    currency: &str,
    entry: &str,
) -> Result<()> {
    let bad = || invalid("Cannot verify the issued advance and subsequent statement history.");
    let history = load(c, release)?;
    let (original, evidence) = history
        .iter()
        .find_map(|r| {
            let e = r.evidence.as_ref()?;
            (e.entry == entry && r.payee_id == payee && r.currency == currency).then_some((r, e))
        })
        .ok_or_else(bad)?;
    let allowed: Vec<_> = history
        .iter()
        .filter(|r| {
            r.original(&history)
                .is_some_and(|root| root.draft == original.draft)
        })
        .map(Review::provenance)
        .collect();
    let mut stmt = c.conn().prepare(
        "SELECT l.release_id,l.approved_terms,l.kind FROM ledger l
         JOIN statements s ON s.id=l.statement_id JOIN scoped_periods p ON p.id=s.royalty_period_id
         WHERE l.payee_id=? AND l.currency=? AND p.period_end>? AND l.kind!='payment'
         AND NOT EXISTS (SELECT 1 FROM separate_royalties WHERE ledger_id=l.id)",
    )?;
    let mut rows = stmt.query(params![payee, currency, evidence.through])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(2)? != "royalty"
            || row.get::<_, Option<String>>(0)?.as_deref() != Some(release)
            || row
                .get::<_, Option<String>>(1)?
                .is_none_or(|terms| !allowed.contains(&terms))
        {
            return Err(bad());
        }
    }
    Ok(())
}

pub(crate) enum SignedScope {
    Advance(String),
    Independent { draft: String, version: i64 },
}

pub(crate) struct Allocation {
    pub split: Split,
    pub terms: Option<String>,
    pub scope: Option<SignedScope>,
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
    let mut matched: Option<usize> = None;
    for (i, r) in history.iter().enumerate() {
        if end < r.start || start >= r.until {
            continue;
        }
        // An amendment can outlast the original. Its own interval controls
        // a report wholly inside it, even across the earlier expiry.
        if history[i + 1..]
            .iter()
            .any(|a| a.supersedes.as_ref() == Some(&r.digest) && start >= a.start && end < a.until)
        {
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
                scope: None,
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
                        // A verified, same-scope amendment inherits the original
                        // advance. A new independent approval cannot consume it.
                        scope: source.and_then(|r| {
                            let original = r.original(&history)?;
                            Some(match &original.evidence {
                                Some(e) => SignedScope::Advance(e.entry.clone()),
                                None => SignedScope::Independent {
                                    draft: original.draft.clone(),
                                    version: original.version,
                                },
                            })
                        }),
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
