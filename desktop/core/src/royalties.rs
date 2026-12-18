//! Royalties: sales report import, splits, the payee ledger, statements and payout runs
//! (labelkit 0066).
//!
//! Money is stored as integer millionths of the report currency ("micros") and never as a
//! float. Every change to what a payee is owed is a ledger entry: positive is owed to the
//! payee, negative is owed by them (an advance, a recoupable expense, a payment). A statement
//! closes a period; a report that arrives after its period closed goes into the next one.
//! LabelKit never moves money: a payout run is approved by a person and written as a file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::contracts::approval;
use crate::db::{Catalogue, new_id, now, valid_date};
use crate::{Error, Result};

pub(crate) const MIGRATION: &str = r#"
CREATE TABLE report_profiles (
    source TEXT PRIMARY KEY,
    mapping TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE royalty_periods (
    id TEXT PRIMARY KEY,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL UNIQUE,
    closed_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE sales_reports (
    id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    file_name TEXT NOT NULL,
    sha256 TEXT NOT NULL UNIQUE,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL,
    row_count INTEGER NOT NULL,
    unmatched INTEGER NOT NULL,
    royalty_period_id TEXT REFERENCES royalty_periods(id),
    imported_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE sales (
    id INTEGER PRIMARY KEY,
    report_id TEXT NOT NULL REFERENCES sales_reports(id) ON DELETE CASCADE,
    isrc TEXT,
    upc TEXT,
    release_id TEXT REFERENCES releases(id),
    recording_id TEXT REFERENCES recordings(id),
    store TEXT NOT NULL,
    territory TEXT,
    units INTEGER NOT NULL,
    net_micros INTEGER NOT NULL,
    currency TEXT NOT NULL,
    -- The period the sale was counted in. A row that matches no release stays uncounted until
    -- it does, so it can still reach its payees in a later period.
    royalty_period_id TEXT REFERENCES royalty_periods(id)
);
CREATE INDEX sales_report_idx ON sales(report_id);
CREATE INDEX sales_release_idx ON sales(release_id);
CREATE TABLE payees (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    email TEXT,
    iban TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE royalty_splits (
    release_id TEXT NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    share_ppm INTEGER NOT NULL CHECK (share_ppm > 0 AND share_ppm <= 1000000),
    contract_id TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    PRIMARY KEY (release_id, payee_id)
);
CREATE TABLE statements (
    id TEXT PRIMARY KEY,
    royalty_period_id TEXT NOT NULL REFERENCES royalty_periods(id),
    payee_id TEXT NOT NULL REFERENCES payees(id),
    currency TEXT NOT NULL,
    opening_micros INTEGER NOT NULL,
    earned_micros INTEGER NOT NULL,
    charged_micros INTEGER NOT NULL,
    paid_micros INTEGER NOT NULL,
    closing_micros INTEGER NOT NULL,
    issued_at TEXT NOT NULL,
    author TEXT NOT NULL,
    UNIQUE (royalty_period_id, payee_id, currency)
);
CREATE TABLE ledger (
    id TEXT PRIMARY KEY,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    release_id TEXT REFERENCES releases(id),
    kind TEXT NOT NULL CHECK (kind IN ('royalty', 'advance', 'expense', 'payment', 'adjustment')),
    amount_micros INTEGER NOT NULL,
    currency TEXT NOT NULL,
    statement_id TEXT REFERENCES statements(id),
    note TEXT,
    on_date TEXT NOT NULL,
    at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE INDEX ledger_payee_idx ON ledger(payee_id, currency);
-- What a royalty ledger entry was made of when its period closed, per store, so an issued
-- statement never changes when a split changes later.
CREATE TABLE royalty_lines (
    ledger_id TEXT NOT NULL REFERENCES ledger(id),
    store TEXT NOT NULL,
    units INTEGER NOT NULL,
    net_micros INTEGER NOT NULL,
    share_ppm INTEGER NOT NULL,
    amount_micros INTEGER NOT NULL,
    PRIMARY KEY (ledger_id, store)
);
CREATE TABLE payout_runs (
    id TEXT PRIMARY KEY,
    currency TEXT NOT NULL,
    minimum_micros INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    approved_at TEXT,
    approved_by TEXT,
    -- The payment file written on approval, kept so it can be saved again.
    payment_file TEXT,
    author TEXT NOT NULL
);
CREATE UNIQUE INDEX payout_runs_one_open ON payout_runs(currency) WHERE approved_at IS NULL;
CREATE TABLE payout_items (
    run_id TEXT NOT NULL REFERENCES payout_runs(id) ON DELETE CASCADE,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    amount_micros INTEGER NOT NULL CHECK (amount_micros > 0),
    PRIMARY KEY (run_id, payee_id)
);
"#;

pub const MICROS: i64 = 1_000_000;

// ---------------------------------------------------------------- money

/// Parse an amount as a report writes it: "1,234.56", "1.234,56", "1 234,56", "-0.004321",
/// "(12.50)", "€ 12", "12 EUR". `decimal` is the report's decimal separator. Anything else,
/// such as "1e3" or "12.34.56", is refused rather than read as some other number.
pub fn parse_amount(raw: &str, decimal: char) -> Option<i64> {
    let thousands = if decimal == ',' { '.' } else { ',' };
    let is_currency = |c: char| c.is_alphabetic() || matches!(c, '€' | '$' | '£' | '¥' | '₩' | '₹');
    let strip = |t: &str| -> String {
        t.trim()
            .trim_start_matches(|c: char| is_currency(c) || c.is_whitespace())
            .trim_end_matches(|c: char| is_currency(c) || c.is_whitespace())
            .to_string()
    };
    let mut s = strip(raw);
    let mut negative = false;
    if s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        negative = true;
        s = strip(&s[1..s.len() - 1]);
    }
    if let Some(rest) = s.strip_prefix('-').or_else(|| s.strip_prefix('−')) {
        negative = !negative;
        s = strip(rest);
    } else if let Some(rest) = s.strip_prefix('+') {
        s = strip(rest);
    }
    if s.is_empty() {
        return None;
    }
    let (whole, frac) = match s.split_once(decimal) {
        Some((w, f)) => (w, Some(f)),
        None => (s.as_str(), None),
    };
    if let Some(f) = frac
        && (f.is_empty() && whole.is_empty() || !f.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    // The whole part is plain digits, or digits grouped in threes by one separator.
    let groups: Vec<&str> = whole
        .split(|c: char| {
            c == thousands || c == '\'' || c == ' ' || c == '\u{a0}' || c == '\u{202f}'
        })
        .collect();
    if !groups.iter().all(|g| g.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    if groups.len() > 1
        && (groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3))
    {
        return None;
    }
    let digits: String = groups.concat();
    if digits.is_empty() && frac.is_none_or(str::is_empty) {
        return None;
    }
    let whole: i64 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    // Round half away from zero at the sixth decimal.
    let frac: Vec<u32> = frac
        .unwrap_or("")
        .chars()
        .map(|c| c.to_digit(10))
        .collect::<Option<_>>()?;
    let mut micros: i64 = 0;
    for i in 0..6 {
        micros = micros * 10 + i64::from(frac.get(i).copied().unwrap_or(0));
    }
    if frac.get(6).is_some_and(|d| *d >= 5) {
        micros += 1;
    }
    let total = whole.checked_mul(MICROS)?.checked_add(micros)?;
    Some(if negative { -total } else { total })
}

/// An amount a person typed, in either convention: "1234,56", "1.234,56", "1,234.56",
/// "250". Input that reads as two different numbers, such as "1.234", is refused.
pub fn parse_typed_amount(raw: &str) -> std::result::Result<i64, String> {
    match (parse_amount(raw, '.'), parse_amount(raw, ',')) {
        (Some(a), Some(b)) if a != b => Err(format!(
            "\"{}\" could mean {} or {}; write it as 1234,56 or 1234.56",
            raw.trim(),
            format_money(a, "").trim_end(),
            format_money(b, "").trim_end()
        )),
        (Some(a), _) | (None, Some(a)) => Ok(a),
        (None, None) => Err("a number such as 250 or 250,00".into()),
    }
}

/// "1.234,56 EUR": two decimals, European separators, rounded to nearest cent, ties to even.
pub fn format_money(micros: i64, currency: &str) -> String {
    display_money(micros, currency, true)
}

fn display_money(micros: i64, currency: &str, ties_even: bool) -> String {
    let magnitude = micros.unsigned_abs();
    let cents = magnitude / 10_000;
    let remainder = magnitude % 10_000;
    let cents = cents
        + u64::from(remainder > 5_000 || (remainder == 5_000 && (!ties_even || cents % 2 == 1)));
    let whole = cents / 100;
    let mut digits = whole.to_string();
    let mut grouped = String::new();
    while digits.len() > 3 {
        let tail = digits.split_off(digits.len() - 3);
        grouped = format!(".{tail}{grouped}");
    }
    let sign = if micros < 0 && cents > 0 { "-" } else { "" };
    format!("{sign}{digits}{grouped},{:02} {currency}", cents % 100)
}

/// A share of `micros` at `ppm` parts per million, rounded down to the micro.
pub fn share(micros: i64, ppm: i64) -> i64 {
    let v = i128::from(micros) * i128::from(ppm);
    let q = v.div_euclid(1_000_000);
    q as i64
}

// ---------------------------------------------------------------- report import

/// Which column of a distributor's CSV holds what. Saved per source, so a report format is
/// mapped once by a person and never guessed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportMapping {
    pub isrc: Option<String>,
    pub upc: Option<String>,
    pub store: Option<String>,
    pub territory: Option<String>,
    pub units: Option<String>,
    pub net: String,
    pub gross: Option<String>,
    pub fee_percent: Option<String>,
    /// The column with each row's currency, or none when `currency` applies to the whole file.
    pub currency_column: Option<String>,
    pub currency: Option<String>,
    /// '.' or ','.
    pub decimal: char,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CsvPreview {
    pub delimiter: char,
    pub headers: Vec<String>,
    pub sample: Vec<Vec<String>>,
    pub saved: Option<ReportMapping>,
}

fn sniff_delimiter(text: &str) -> u8 {
    let first = text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .unwrap_or("");
    // Count separators outside quoted fields only.
    let mut quoted = false;
    let mut counts = [0usize; 4];
    for c in first.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            '|' if !quoted => counts[3] += 1,
            _ => {}
        }
    }
    let best = (0..4)
        .max_by_key(|i| (counts[*i], std::cmp::Reverse(*i)))
        .unwrap_or(0);
    if counts[best] == 0 {
        b','
    } else {
        b",;\t|"[best]
    }
}

fn reader(text: &str) -> csv::Reader<&[u8]> {
    csv::ReaderBuilder::new()
        .delimiter(sniff_delimiter(text))
        .flexible(true)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes())
}

pub fn preview(cat: &Catalogue, source: &str, text: &str) -> Result<CsvPreview> {
    let mut r = reader(text);
    let headers: Vec<String> = r
        .headers()
        .map_err(|_| Error::Invalid("the report is not a readable CSV file".into()))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let sample = r
        .records()
        .take(5)
        .filter_map(|rec| rec.ok())
        .map(|rec| rec.iter().map(str::to_string).collect())
        .collect();
    Ok(CsvPreview {
        delimiter: char::from(sniff_delimiter(text)),
        headers,
        sample,
        saved: mapping(cat, source)?,
    })
}

pub fn mapping(cat: &Catalogue, source: &str) -> Result<Option<ReportMapping>> {
    let raw: Option<String> = cat
        .conn()
        .query_row(
            "SELECT mapping FROM report_profiles WHERE source = ?1",
            [source.trim()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|m| serde_json::from_str(&m).ok()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportImport {
    pub report_id: String,
    pub rows: usize,
    pub matched: usize,
    pub unmatched: usize,
    /// Sum of net receipts per currency, in micros.
    pub totals: BTreeMap<String, i64>,
    pub problems: Vec<String>,
}

// A source rate is a decimal percentage, never a currency or a grouped amount.
fn fee_rate(raw: Option<&str>) -> Result<Option<i64>> {
    let Some(raw) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        Error::Invalid(
            "Distributor fee must be at least 0% and below 100%, with up to four decimal places."
                .into(),
        )
    };
    let v = raw
        .strip_suffix('%')
        .unwrap_or(raw)
        .trim()
        .replace(',', ".");
    let (whole, fraction) = v.split_once('.').unwrap_or((&v, ""));
    if whole.is_empty()
        || fraction.len() > 4
        || v.ends_with('.')
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(invalid());
    }
    let ppm = parse_amount(&v, '.').ok_or_else(invalid)? / 100;
    if ppm >= MICROS {
        return Err(invalid());
    }
    Ok(Some(ppm))
}

// Invert the fee per sale, rounding half away from zero so refunds reverse sales.
fn derive_gross(net: i64, ppm: i64) -> Result<i64> {
    let divisor = i128::from(MICROS - ppm);
    let scaled = i128::from(net) * i128::from(MICROS);
    i64::try_from((scaled + scaled.signum() * (divisor / 2)) / divisor)
        .map_err(|_| Error::Invalid("Derived gross is too large.".into()))
}

/// Import one sales report. The same file is refused a second time (by its SHA-256).
pub fn import_report(
    cat: &Catalogue,
    source: &str,
    file_name: &str,
    text: &str,
    period_start: &str,
    period_end: &str,
    map: &ReportMapping,
) -> Result<ReportImport> {
    let source = source.trim();
    if source.is_empty() {
        return Err(Error::Invalid(
            "name the report's source, such as the distributor".into(),
        ));
    }
    let (Some(start), Some(end)) = (valid_date(period_start), valid_date(period_end)) else {
        return Err(Error::Invalid(
            "the report period needs a start and an end date".into(),
        ));
    };
    if end < start {
        return Err(Error::Invalid(
            "the report period ends before it starts".into(),
        ));
    }
    if !matches!(map.decimal, '.' | ',') {
        return Err(Error::Invalid("the decimal separator is . or ,".into()));
    }
    let fixed_currency = map
        .currency
        .as_deref()
        .map(|c| c.trim().to_uppercase())
        .filter(|c| !c.is_empty());
    if map.currency_column.is_none() && fixed_currency.as_deref().is_none_or(|c| c.len() != 3) {
        return Err(Error::Invalid(
            "give the report's currency, such as EUR".into(),
        ));
    }
    let sha = {
        use sha2::{Digest, Sha256};
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let already: Option<String> = cat
        .conn()
        .query_row(
            "SELECT file_name FROM sales_reports WHERE sha256 = ?1",
            [&sha],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(name) = already {
        return Err(Error::Invalid(format!(
            "this report was already imported as {name}"
        )));
    }

    let mut r = reader(text);
    let headers: Vec<String> = r
        .headers()
        .map_err(|_| Error::Invalid("the report is not a readable CSV file".into()))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let col = |name: &Option<String>| -> Result<Option<usize>> {
        match name {
            None => Ok(None),
            Some(n) => headers
                .iter()
                .position(|h| h == n)
                .map(Some)
                .ok_or_else(|| Error::Invalid(format!("the report has no column \"{n}\""))),
        }
    };
    let c_isrc = col(&map.isrc)?;
    let c_upc = col(&map.upc)?;
    if c_isrc.is_none() && c_upc.is_none() {
        return Err(Error::Invalid("map an ISRC or a UPC column".into()));
    }
    let c_store = col(&map.store)?;
    let c_territory = col(&map.territory)?;
    let c_units = col(&map.units)?;
    let c_net = col(&Some(map.net.clone()))?.expect("net is always mapped");
    let c_gross = col(&map.gross)?;
    let rate = fee_rate(map.fee_percent.as_deref())?;
    if c_gross == Some(c_net) || (c_gross.is_some() && rate.is_some()) {
        return Err(Error::Invalid(
            "Choose a separate gross column or a source fee for net-only reports.".into(),
        ));
    }
    let c_currency = col(&map.currency_column)?;

    let tx = cat.conn().unchecked_transaction()?;
    let report_id = new_id();
    let mut out = ReportImport {
        report_id: report_id.clone(),
        ..Default::default()
    };
    let mut rows = Vec::new();
    for (i, rec) in r.records().enumerate() {
        let line = i + 2;
        let rec = match rec {
            Ok(rec) => rec,
            Err(_) => {
                out.problems
                    .push(format!("line {line}: unreadable, skipped"));
                continue;
            }
        };
        let get = |c: Option<usize>| {
            c.and_then(|c| rec.get(c))
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        if rec.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        let Some(net) = get(Some(c_net)).and_then(|v| parse_amount(v, map.decimal)) else {
            out.problems
                .push(format!("line {line}: no readable net amount, skipped"));
            continue;
        };
        let gross = if let Some(ppm) = rate {
            Some(derive_gross(net, ppm)?)
        } else {
            get(c_gross)
                .map(|v| {
                    parse_amount(v, map.decimal).ok_or_else(|| {
                        Error::Invalid(format!("line {line}: unreadable gross amount"))
                    })
                })
                .transpose()?
        };
        let currency = get(c_currency)
            .map(str::to_uppercase)
            .or_else(|| fixed_currency.clone());
        let Some(currency) =
            currency.filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_alphabetic()))
        else {
            out.problems
                .push(format!("line {line}: no currency, skipped"));
            continue;
        };
        let isrc = get(c_isrc).map(crate::ids::normalize_isrc);
        let upc = get(c_upc).and_then(crate::ids::canonical_gtin);
        let units = get(c_units)
            .and_then(|v| parse_amount(v, map.decimal))
            .map_or(0, |m| m / MICROS);
        rows.push((
            isrc,
            upc,
            get(c_store).unwrap_or("unknown").to_string(),
            get(c_territory).map(str::to_string),
            units,
            net,
            gross,
            currency,
        ));
    }
    if rows.is_empty() {
        return Err(Error::Invalid(
            "the report has no rows LabelKit could read".into(),
        ));
    }

    tx.execute(
        "INSERT INTO sales_reports (id, source, file_name, sha256, period_start, period_end, row_count, unmatched, imported_at, author)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8)",
        params![report_id, source, file_name, sha, period_start, period_end, now(), cat.author()],
    )?;
    for (isrc, upc, store, territory, units, net, gross, currency) in &rows {
        let (release_id, recording_id) = match_sale(cat, isrc.as_deref(), upc.as_deref())?;
        if release_id.is_some() {
            out.matched += 1;
        } else {
            out.unmatched += 1;
        }
        let total = out.totals.entry(currency.clone()).or_default();
        *total = total.checked_add(*net).ok_or_else(|| {
            Error::Invalid(format!(
                "the {currency} total of this report is too large to be a real sales report"
            ))
        })?;
        tx.execute(
            "INSERT INTO sales (report_id, isrc, upc, release_id, recording_id, store, territory, units, net_micros, currency, gross_micros, fee_ppm)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![report_id, isrc, upc, release_id, recording_id, store, territory, units, net, currency, gross, rate],
        )?;
    }
    out.rows = rows.len();
    tx.execute(
        "UPDATE sales_reports SET row_count = ?2, unmatched = ?3 WHERE id = ?1",
        params![report_id, out.rows as i64, out.unmatched as i64],
    )?;
    tx.execute(
        "INSERT INTO report_profiles (source, mapping, updated_at, author) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (source) DO UPDATE SET mapping = excluded.mapping, updated_at = excluded.updated_at, author = excluded.author",
        params![source, serde_json::to_string(map)?, now(), cat.author()],
    )?;
    cat.log("sales_reports", &report_id, "import", Some(file_name))?;
    tx.commit()?;
    if out.unmatched > 0 {
        out.problems.push(format!(
            "{} row(s) match no release in the catalogue; their income stays with the label until they do",
            out.unmatched
        ));
    }
    Ok(out)
}

/// A sale belongs to the release with its UPC; without one, to the only release holding its
/// ISRC, or the earliest of several.
fn match_sale(
    cat: &Catalogue,
    isrc: Option<&str>,
    upc: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    let recording_id: Option<String> = match isrc {
        Some(i) => cat
            .conn()
            .query_row("SELECT id FROM recordings WHERE isrc = ?1", [i], |r| {
                r.get(0)
            })
            .optional()?,
        None => None,
    };
    if let Some(u) = upc
        && let Some(id) = cat
            .conn()
            .query_row("SELECT id FROM releases WHERE upc = ?1", [u], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
    {
        return Ok((Some(id), recording_id));
    }
    let release = match &recording_id {
        Some(rec) => cat
            .conn()
            .query_row(
                "SELECT r.id FROM release_tracks t JOIN releases r ON r.id = t.release_id
                 WHERE t.recording_id = ?1 ORDER BY coalesce(r.release_date, '9999'), r.id LIMIT 1",
                [rec],
                |r| r.get(0),
            )
            .optional()?,
        None => None,
    };
    Ok((release, recording_id))
}

/// Match rows imported before their release was in the catalogue.
pub fn rematch(cat: &Catalogue) -> Result<usize> {
    Ok(rematch_summary(cat)?.matched)
}

#[derive(Default, Serialize)]
pub struct MatchSummary {
    pub matched: usize,
    pub blocked: usize,
    pub first_conflict: Option<String>,
}

pub fn rematch_summary(cat: &Catalogue) -> Result<MatchSummary> {
    let tx = cat.conn().unchecked_transaction()?;
    let mut result = MatchSummary::default();
    let mut approvals = BTreeMap::new();
    let mut matches = Vec::new();
    {
        let mut stmt=tx.prepare(
            "SELECT r.period_start,r.period_end,s.territory,r.file_name,s.currency,s.id,s.isrc,s.upc
             FROM sales s JOIN sales_reports r ON r.id=s.report_id
             WHERE s.release_id IS NULL AND s.royalty_period_id IS NULL ORDER BY s.id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(5)?;
            let isrc: Option<String> = row.get(6)?;
            let upc: Option<String> = row.get(7)?;
            let (release, recording) = match_sale(cat, isrc.as_deref(), upc.as_deref())?;
            let Some(release) = release else { continue };
            let history = match approvals.entry(release.clone()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(approval::load(cat, &release)?)
                }
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            };
            // Never strand a closed report with an incompatible, unremovable link.
            // Keep the row unmatched so correcting the catalogue and retrying is safe.
            if !history.is_empty() {
                match approval::report_terms(history, &release, row) {
                    Err(Error::Invalid(message)) => {
                        result.blocked += 1;
                        result.first_conflict.get_or_insert(message);
                        continue;
                    }
                    Err(e) => return Err(e),
                    Ok(_) => {}
                }
            }
            matches.push((id, release, recording));
        }
    }
    for (id, release, recording) in matches {
        result.matched+=tx.execute(
            "UPDATE sales SET release_id=?2,recording_id=?3 WHERE id=?1 AND release_id IS NULL AND royalty_period_id IS NULL",
            params![id,release,recording])?;
    }
    cat.conn().execute(
        "UPDATE sales_reports SET unmatched = (SELECT count(*) FROM sales s WHERE s.report_id = sales_reports.id AND s.release_id IS NULL)",
        [],
    )?;
    tx.commit()?;
    Ok(result)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportRow {
    pub id: String,
    pub source: String,
    pub file_name: String,
    pub period_start: String,
    pub period_end: String,
    pub rows: i64,
    pub unmatched: i64,
    pub closed: bool,
    pub totals: BTreeMap<String, i64>,
}

pub fn reports(cat: &Catalogue) -> Result<Vec<ReportRow>> {
    let mut stmt = cat.conn().prepare(
        "SELECT id, source, file_name, period_start, period_end, row_count, unmatched, royalty_period_id IS NOT NULL
         FROM sales_reports ORDER BY period_end DESC, imported_at DESC",
    )?;
    let mut rows: Vec<ReportRow> = stmt
        .query_map([], |r| {
            Ok(ReportRow {
                id: r.get(0)?,
                source: r.get(1)?,
                file_name: r.get(2)?,
                period_start: r.get(3)?,
                period_end: r.get(4)?,
                rows: r.get(5)?,
                unmatched: r.get(6)?,
                closed: r.get(7)?,
                totals: BTreeMap::new(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for row in &mut rows {
        let mut s = cat.conn().prepare(
            "SELECT currency, sum(net_micros) FROM sales WHERE report_id = ?1 GROUP BY currency",
        )?;
        row.totals = s
            .query_map([&row.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(rows)
}

/// Remove a report that is not yet on a statement, for example one imported with the wrong
/// mapping. A report on a statement is part of the books and can't be removed.
pub fn remove_report(cat: &Catalogue, id: &str) -> Result<()> {
    let closed: Option<bool> = cat
        .conn()
        .query_row(
            "SELECT royalty_period_id IS NOT NULL FROM sales_reports WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    match closed {
        None => Err(Error::NotFound("report".into())),
        Some(true) => Err(Error::Invalid(
            "this report is on issued statements and stays in the books".into(),
        )),
        Some(false) => {
            cat.conn()
                .execute("DELETE FROM sales_reports WHERE id = ?1", [id])?;
            cat.log("sales_reports", id, "delete", None)
        }
    }
}

// ---------------------------------------------------------------- payees and splits

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payee {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    pub iban: Option<String>,
}

pub fn ensure_payee(cat: &Catalogue, name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(Error::Invalid("payee name cannot be empty".into()));
    }
    if let Some(id) = cat
        .conn()
        .query_row("SELECT id FROM payees WHERE name = ?1", [&name], |r| {
            r.get(0)
        })
        .optional()?
    {
        return Ok(id);
    }
    let id = new_id();
    cat.conn().execute(
        "INSERT INTO payees (id, name, updated_at, author) VALUES (?1, ?2, ?3, ?4)",
        params![id, name, now(), cat.author()],
    )?;
    cat.log("payees", &id, "insert", Some(&name))?;
    Ok(id)
}

/// IBAN: letters, digits, mod-97 check.
pub fn valid_iban(raw: &str) -> Option<String> {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    if !(15..=34).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let rearranged = format!("{}{}", &s[4..], &s[..4]);
    let mut rem: u32 = 0;
    for c in rearranged.chars() {
        let v = c.to_digit(36)?;
        for d in v.to_string().chars() {
            rem = (rem * 10 + d.to_digit(10)?) % 97;
        }
    }
    (rem == 1).then_some(s)
}

pub fn update_payee(
    cat: &Catalogue,
    id: &str,
    email: Option<&str>,
    iban: Option<&str>,
) -> Result<Payee> {
    let email = email.map(str::trim).filter(|e| !e.is_empty());
    if let Some(e) = email
        && (!e.contains('@') || e.contains(' '))
    {
        return Err(Error::Invalid(
            "that email address doesn't look right".into(),
        ));
    }
    let iban = match iban.map(str::trim).filter(|v| !v.is_empty()) {
        None => None,
        Some(v) => Some(
            valid_iban(v)
                .ok_or_else(|| Error::Invalid("the IBAN's check digits don't match".into()))?,
        ),
    };
    let n = cat.conn().execute(
        "UPDATE payees SET email = ?2, iban = ?3, updated_at = ?4, author = ?5 WHERE id = ?1",
        params![id, email, iban, now(), cat.author()],
    )?;
    if n == 0 {
        return Err(Error::NotFound("payee".into()));
    }
    cat.log("payees", id, "update", None)?;
    payee(cat, id)
}

pub fn payee(cat: &Catalogue, id: &str) -> Result<Payee> {
    cat.conn()
        .query_row(
            "SELECT id, name, email, iban FROM payees WHERE id = ?1",
            [id],
            |r| {
                Ok(Payee {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    email: r.get(2)?,
                    iban: r.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| Error::NotFound("payee".into()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayeeSummary {
    pub payee: Payee,
    /// Current balance per currency, in micros: positive is owed to the payee.
    pub balances: BTreeMap<String, i64>,
    pub separate: Vec<SeparateBalance>,
    pub releases: i64,
}

pub fn payees(cat: &Catalogue) -> Result<Vec<PayeeSummary>> {
    let mut stmt = cat.conn().prepare("SELECT id FROM payees ORDER BY name")?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.into_iter()
        .map(|id| {
            let releases = cat.conn().query_row(
                "SELECT count(*) FROM royalty_splits WHERE payee_id = ?1",
                [&id],
                |r| r.get(0),
            )?;
            Ok(PayeeSummary {
                balances: balances(cat, &id)?,
                separate: separate_balances(cat, &id, None)?,
                payee: payee(cat, &id)?,
                releases,
            })
        })
        .collect()
}

/// Primary ledger balance per currency, excluding independent signed balances.
pub fn balances(cat: &Catalogue, payee_id: &str) -> Result<BTreeMap<String, i64>> {
    let mut stmt = cat.conn().prepare(
        "SELECT currency, sum(amount_micros) FROM ledger WHERE payee_id = ?1 AND NOT EXISTS (SELECT 1 FROM separate_royalties WHERE ledger_id=ledger.id) GROUP BY currency",
    )?;
    Ok(stmt
        .query_map([payee_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub payee_id: String,
    pub payee: String,
    pub share_ppm: i64,
    pub contract_id: Option<String>,
}

pub fn splits(cat: &Catalogue, release_id: &str) -> Result<Vec<Split>> {
    let mut stmt = cat.conn().prepare(
        "SELECT s.payee_id, p.name, s.share_ppm, s.contract_id FROM royalty_splits s
         JOIN payees p ON p.id = s.payee_id WHERE s.release_id = ?1 ORDER BY s.share_ppm DESC, p.name",
    )?;
    Ok(stmt
        .query_map([release_id], |r| {
            Ok(Split {
                payee_id: r.get(0)?,
                payee: r.get(1)?,
                share_ppm: r.get(2)?,
                contract_id: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// "50", "50%", "12,5" or "12.5" percent to parts per million.
pub fn parse_percent(raw: &str) -> Option<i64> {
    let v = raw.trim().trim_end_matches('%').trim().replace(',', ".");
    let micros = parse_amount(&v, '.')?;
    let ppm = micros / 100;
    (ppm > 0 && ppm <= MICROS && micros % 100 == 0).then_some(ppm)
}

/// Give `payee` `percent` of the release's net receipts. All shares on a release add up to
/// at most 100%; what is left stays with the label.
pub fn set_split(
    cat: &Catalogue,
    release_id: &str,
    payee_name: &str,
    percent: &str,
    contract_id: Option<&str>,
) -> Result<()> {
    let ppm = parse_percent(percent)
        .ok_or_else(|| Error::Invalid("share: a percentage above 0 and up to 100".into()))?;
    cat.release(release_id)?;
    // One transaction: a rejected share leaves no new payee behind.
    let tx = cat.conn().unchecked_transaction()?;
    let payee_id = ensure_payee(cat, payee_name)?;
    let others: i64 = cat.conn().query_row(
        "SELECT coalesce(sum(share_ppm), 0) FROM royalty_splits WHERE release_id = ?1 AND payee_id <> ?2",
        params![release_id, payee_id],
        |r| r.get(0),
    )?;
    if others + ppm > MICROS {
        return Err(Error::Invalid(format!(
            "shares on this release would add up to {}%",
            format_percent(others + ppm)
        )));
    }
    cat.conn().execute(
        "INSERT INTO royalty_splits (release_id, payee_id, share_ppm, contract_id, updated_at, author)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (release_id, payee_id) DO UPDATE SET share_ppm = excluded.share_ppm,
           contract_id = coalesce(excluded.contract_id, royalty_splits.contract_id),
           updated_at = excluded.updated_at, author = excluded.author",
        params![release_id, payee_id, ppm, contract_id, now(), cat.author()],
    )?;
    approval::validate_manual(cat, release_id)?;
    cat.log("royalty_splits", release_id, "upsert", Some(&payee_id))?;
    tx.commit()?;
    Ok(())
}

pub fn remove_split(cat: &Catalogue, release_id: &str, payee_id: &str) -> Result<()> {
    cat.conn().execute(
        "DELETE FROM royalty_splits WHERE release_id = ?1 AND payee_id = ?2",
        params![release_id, payee_id],
    )?;
    cat.log("royalty_splits", release_id, "delete", Some(payee_id))
}

pub fn format_percent(ppm: i64) -> String {
    let s = format!("{}.{:04}", ppm / 10_000, ppm % 10_000);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---------------------------------------------------------------- ledger

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub release_id: Option<String>,
    pub release: Option<String>,
    pub kind: String,
    pub amount_micros: i64,
    pub currency: String,
    pub on_date: String,
    pub note: Option<String>,
    pub statement_id: Option<String>,
}

/// Provisioned locally per label after validation, like contract owner grants.
pub fn recoupment_releases(cat: &Catalogue) -> Result<Vec<String>> {
    let mut stmt = cat
        .conn()
        .prepare("SELECT id FROM releases JOIN recoupment_labels USING(label_id) ORDER BY id")?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn require_recoupment(cat: &Catalogue, release: &str) -> Result<()> {
    if !cat.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM releases JOIN recoupment_labels USING(label_id) WHERE id=?)",
        [release],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Invalid("Recoupment is off for this label.".into()));
    }
    Ok(())
}

// A signed agreement without an advance keeps its own balance alongside
// a verified advance. An unsigned share can never enter either balance.
fn check_scope(
    cat: &Catalogue,
    payee: &str,
    currency: &str,
    end: &str,
    opening: i64,
    attributed: &BTreeMap<String, approval::SignedScope>,
) -> Result<()> {
    let bad = || {
        Error::Invalid("Cannot close this balance without verified signed scope and attribution. Issue an advance separately before linking its signed terms.".into())
    };
    let mut stmt = cat.conn().prepare(
        "SELECT id,release_id,kind,statement_id IS NULL FROM ledger
         WHERE payee_id=? AND currency=? AND (statement_id IS NOT NULL OR on_date<=?)
         AND (statement_id IS NULL OR kind IN ('advance','expense'))",
    )?;
    let mut rows = stmt.query(params![payee, currency, end])?;
    let mut advance = None;
    let mut earnings = Vec::new();
    let mut payment = false;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let release: Option<String> = row.get(1)?;
        match row.get::<_, String>(2)?.as_str() {
            "advance" => {
                let release = release.ok_or_else(bad)?;
                require_recoupment(cat, &release)?;
                let pending: bool = row.get(3)?;
                if advance.is_some() || (pending && opening != 0) {
                    return Err(bad());
                }
                advance = Some((id, release, pending));
            }
            "royalty" => earnings.push((id, release)),
            "payment" => payment = true,
            _ => return Err(bad()),
        }
    }
    if let Some((entry, release, pending)) = advance {
        if !pending {
            approval::check_carry(cat, &release, payee, currency, &entry)?;
        }
        for (id, source) in earnings {
            if pending {
                return Err(bad());
            }
            match attributed.get(&id) {
                Some(approval::SignedScope::Advance(target))
                    if source.as_ref() == Some(&release) && target == &entry => {}
                Some(approval::SignedScope::Independent { draft, version }) => {
                    let inserted = cat.conn().execute(
                        "INSERT INTO separate_royalties (ledger_id,original_draft,scope_name)
                         SELECT ?1,?2,release_upc || ' · v' || ?3 FROM royalty_lines WHERE ledger_id=?1 LIMIT 1",
                        params![id, draft, version],
                    )?;
                    if inserted != 1 {
                        return Err(bad());
                    }
                }
                _ => return Err(bad()),
            }
        }
        if payment {
            require_single_balance(cat.conn(), payee, currency)?;
        }
    }
    Ok(())
}

/// Issue an isolated release advance before reviewing its signed terms.
#[allow(clippy::too_many_arguments)]
pub fn add_entry(
    cat: &Catalogue,
    payee_id: &str,
    release_id: Option<&str>,
    kind: &str,
    amount: &str,
    currency: &str,
    on_date: &str,
    note: Option<&str>,
) -> Result<String> {
    let tx = cat.conn().unchecked_transaction()?;
    payee(cat, payee_id)?;
    if kind != "advance" {
        return Err(Error::Invalid(
            "Expenses and adjustments require verified attribution.".into(),
        ));
    }
    require_recoupment(
        cat,
        release_id.ok_or_else(|| Error::Invalid("Choose a release.".into()))?,
    )?;
    let currency = currency.trim().to_uppercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(Error::Invalid(
            "currency: a three-letter code such as EUR".into(),
        ));
    }
    valid_date(on_date).ok_or_else(|| Error::Invalid("date: DD-MM-YYYY".into()))?;
    let value = parse_typed_amount(amount).map_err(|e| Error::Invalid(format!("amount: {e}")))?;
    if value <= 0 {
        return Err(Error::Invalid("Enter a positive advance.".into()));
    }
    let signed = -value;
    let id = new_id();
    cat.conn().execute(
        "INSERT INTO ledger (id, payee_id, release_id, kind, amount_micros, currency, note, on_date, at, author)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, payee_id, release_id, kind, signed, currency, note.map(str::trim).filter(|n| !n.is_empty()), on_date, now(), cat.author()],
    )?;
    cat.log("ledger", &id, "insert", Some(kind))?;
    tx.commit()?;
    Ok(id)
}

/// Delete an entry that is not on a statement yet.
pub fn remove_entry(cat: &Catalogue, id: &str) -> Result<()> {
    let n = cat.conn().execute(
        "DELETE FROM ledger WHERE id = ?1 AND statement_id IS NULL AND kind IN ('advance', 'expense', 'adjustment')",
        [id],
    )?;
    if n == 0 {
        return Err(Error::Invalid(
            "only entries not yet on a statement can be removed".into(),
        ));
    }
    cat.log("ledger", id, "delete", None)
}

pub fn entries(cat: &Catalogue, payee_id: &str) -> Result<Vec<Entry>> {
    let mut stmt = cat.conn().prepare(
        "SELECT l.id, l.release_id, r.title, l.kind, l.amount_micros, l.currency, l.on_date, l.note, l.statement_id
         FROM ledger l LEFT JOIN releases r ON r.id = l.release_id
         WHERE l.payee_id = ?1 ORDER BY l.on_date DESC, l.at DESC",
    )?;
    Ok(stmt
        .query_map([payee_id], |r| {
            Ok(Entry {
                id: r.get(0)?,
                release_id: r.get(1)?,
                release: r.get(2)?,
                kind: r.get(3)?,
                amount_micros: r.get(4)?,
                currency: r.get(5)?,
                on_date: r.get(6)?,
                note: r.get(7)?,
                statement_id: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

// ---------------------------------------------------------------- statements

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeparateBalance {
    pub original_draft: String,
    pub name: String,
    pub currency: String,
    pub opening_micros: i64,
    pub earned_micros: i64,
    pub closing_micros: i64,
    pub totals: [String; 3],
}

// An issued statement includes only ledger rows through its own close.
// Group by the original approved draft, never by a mutable release name.
fn separate_balances(
    cat: &Catalogue,
    payee: &str,
    statement: Option<&str>,
) -> Result<Vec<SeparateBalance>> {
    let mut stmt = cat.conn().prepare(
        "SELECT min(x.scope_name),l.currency,
         sum(CASE WHEN l.statement_id=?2 THEN 0 ELSE l.amount_micros END),
         sum(CASE WHEN l.statement_id=?2 THEN l.amount_micros ELSE 0 END),
         sum(l.amount_micros),x.original_draft
         FROM separate_royalties x JOIN ledger l ON l.id=x.ledger_id
         JOIN statements s ON s.id=l.statement_id JOIN scoped_periods p ON p.id=s.royalty_period_id
         WHERE l.payee_id=?1 AND (?2 IS NULL OR EXISTS(
           SELECT 1 FROM statements target JOIN scoped_periods t ON t.id=target.royalty_period_id
           WHERE target.id=?2 AND target.currency=l.currency AND t.period_end>=p.period_end))
         GROUP BY x.original_draft,l.currency ORDER BY 1,x.original_draft",
    )?;
    Ok(stmt
        .query_map(params![payee, statement], |row| {
            let currency: String = row.get(1)?;
            let opening_micros = row.get(2)?;
            let earned_micros = row.get(3)?;
            let closing_micros = row.get(4)?;
            let totals =
                [opening_micros, earned_micros, closing_micros].map(|v| format_money(v, &currency));
            Ok(SeparateBalance {
                original_draft: row.get(5)?,
                name: row.get(0)?,
                currency,
                opening_micros,
                earned_micros,
                closing_micros,
                totals,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    pub id: String,
    pub period_start: String,
    pub period_end: String,
    pub payee_id: String,
    pub payee: String,
    pub currency: String,
    pub opening_micros: i64,
    pub earned_micros: i64,
    pub charged_micros: i64,
    pub paid_micros: i64,
    pub closing_micros: i64,
    pub issued_at: String,
    pub ties_even: bool,
    pub totals: [String; 5],
    pub separate: Vec<SeparateBalance>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodResult {
    pub period_id: String,
    pub reports: usize,
    pub statements: usize,
    /// The label's part of counted net receipts, per currency.
    pub label_micros: BTreeMap<String, i64>,
    /// Net receipts in closed reports that match no release yet, per currency. They stay with
    /// the label until they match, and are counted in the period after they do.
    pub unmatched_micros: BTreeMap<String, i64>,
}

/// Close the royalty period ending `period_end`: every report not yet on a statement whose
/// own period ends by then is counted, every payee with activity gets a statement, and the
/// period can't be reopened. Corrections go in the next period.
pub fn close_period(cat: &Catalogue, period_start: &str, period_end: &str) -> Result<PeriodResult> {
    let (Some(start), Some(end)) = (valid_date(period_start), valid_date(period_end)) else {
        return Err(Error::Invalid(
            "the period needs a start and an end date".into(),
        ));
    };
    if end < start {
        return Err(Error::Invalid("the period ends before it starts".into()));
    }
    let tx = cat.conn().unchecked_transaction()?;
    let last: Option<String> =
        cat.conn()
            .query_row("SELECT max(period_end) FROM scoped_periods", [], |r| {
                r.get(0)
            })?;
    if let Some(last) = last
        && period_end <= last.as_str()
    {
        return Err(Error::Invalid(format!(
            "statements already run up to {last}; the next period must end later"
        )));
    }
    let period_id = new_id();
    let at = now();
    tx.execute(
        "INSERT INTO scoped_periods (id, period_start, period_end, closed_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![period_id, period_start, period_end, at, cat.author()],
    )?;
    let reports = tx.execute(
        "UPDATE sales_reports SET royalty_period_id = ?1 WHERE royalty_period_id IS NULL AND period_end <= ?2",
        params![period_id, period_end],
    )?;
    // Count every matched sale not yet counted from reports that have reached a period:
    // this period's, and rows of earlier reports that matched a release since.
    tx.execute(
        "UPDATE sales SET royalty_period_id = ?1 WHERE royalty_period_id IS NULL AND release_id IS NOT NULL
         AND report_id IN (SELECT id FROM sales_reports WHERE royalty_period_id IS NOT NULL)",
        [&period_id],
    )?;

    // Net receipts per release, currency and store for this period.
    struct Store {
        name: String,
        units: i64,
        net: i64,
        gross: Option<i64>,
        derived: i64,
        count: i64,
    }
    fn income_for(
        cat: &Catalogue,
        period: &str,
        subset: Option<(&str, &str, &[String])>,
    ) -> Result<BTreeMap<(String, String), Vec<Store>>> {
        let mut income: BTreeMap<(String, String), Vec<Store>> = BTreeMap::new();
        let (release, currency, reports) = match subset {
            Some((r, c, ids)) => (Some(r), Some(c), Some(serde_json::to_string(ids)?)),
            None => (None, None, None),
        };
        let mut stmt = cat.conn().prepare(
            "SELECT release_id, currency, store, sum(units), sum(net_micros),
                    CASE WHEN count(gross_micros) = count(*) THEN sum(gross_micros) END,
                    count(fee_ppm), count(*) FROM sales
             WHERE royalty_period_id = ?1 AND (?2 IS NULL OR
              (release_id=?2 AND currency=?3 AND report_id IN (SELECT value FROM json_each(?4))))
             GROUP BY release_id, currency, store ORDER BY release_id, currency, store",
        )?;
        for row in stmt.query_map(params![period, release, currency, reports], |r| {
            Ok((
                (r.get(0)?, r.get(1)?),
                Store {
                    name: r.get(2)?,
                    units: r.get(3)?,
                    net: r.get(4)?,
                    gross: r.get(5)?,
                    derived: r.get(6)?,
                    count: r.get(7)?,
                },
            ))
        })? {
            let (key, store) = row?;
            income.entry(key).or_default().push(store);
        }
        Ok(income)
    }
    let income = income_for(cat, &period_id, None)?;
    let mut result = PeriodResult {
        period_id: period_id.clone(),
        reports,
        ..Default::default()
    };
    {
        let mut stmt = tx.prepare(
            "SELECT s.currency, sum(s.net_micros) FROM sales s JOIN sales_reports r ON r.id = s.report_id
             WHERE s.release_id IS NULL AND r.royalty_period_id IS NOT NULL GROUP BY s.currency",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (currency, net): (String, i64) = row?;
            result.unmatched_micros.insert(currency, net);
        }
    }
    let mut attributed = BTreeMap::new();
    let mut touched: BTreeSet<(String, String)> = BTreeSet::new();
    for ((release, currency), stores) in &income {
        fn total(mut values: impl Iterator<Item = i64>) -> Result<i64> {
            values
                .try_fold(0i64, i64::checked_add)
                .ok_or_else(|| Error::Invalid("Release total is too large.".into()))
        }
        fn checked_net(stores: &[Store]) -> Result<i64> {
            let net = total(stores.iter().map(|s| s.net))?;
            if stores.iter().all(|s| s.gross.is_some()) {
                let gross = total(stores.iter().filter_map(|s| s.gross))?;
                gross
                    .checked_sub(net)
                    .ok_or_else(|| Error::Invalid("Distributor fee is too large.".into()))?;
            }
            Ok(net)
        }
        let net = checked_net(stores)?;
        let mut paid_out = 0i64;
        let allocations = approval::applicable(cat, release, currency, &period_id)?;
        let approved_payees: BTreeSet<_> = allocations
            .iter()
            .filter(|a| a.terms.is_some())
            .map(|a| a.split.payee_id.clone())
            .collect();
        for approval::Allocation {
            split: s,
            scope,
            terms,
            reports,
        } in allocations
        {
            let subset;
            let stores = if let Some(ids) = reports {
                subset = income_for(cat, &period_id, Some((release, currency, &ids)))?;
                subset
                    .values()
                    .next()
                    .ok_or_else(|| Error::Invalid("Missing report group.".into()))?
            } else {
                stores
            };
            let net = checked_net(stores)?;
            // Each store's share is floored on its own; the entry is their sum, so the
            // statement's detail always adds up to its total.
            let amount = total(stores.iter().map(|store| share(store.net, s.share_ppm)))?;
            if amount == 0 && !approved_payees.contains(&s.payee_id) {
                continue;
            }
            paid_out = total([paid_out, amount].into_iter())?;
            let ledger_id = new_id();
            if let Some(entry) = scope {
                attributed.insert(ledger_id.clone(), entry);
            }
            tx.execute(
                "INSERT INTO ledger (id, payee_id, release_id, kind, amount_micros, currency, note, on_date, at, author, approved_terms)
                 VALUES (?1, ?2, ?3, 'royalty', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![ledger_id, s.payee_id, release, amount, currency,
                    format!("{}% of {}", format_percent(s.share_ppm), format_money(net, currency)),
                    period_end, at, cat.author(), terms],
            )?;
            for store in stores {
                tx.execute(
                    "INSERT INTO royalty_lines (ledger_id, store, units, net_micros, share_ppm, amount_micros,
                     gross_micros, derived_rows, sale_count, release_title, release_upc)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, title, upc FROM releases WHERE id = ?10",
                    params![ledger_id, store.name, store.units, store.net, s.share_ppm, share(store.net, s.share_ppm),
                        store.gross, store.derived, store.count, release],
                )?;
            }
            touched.insert((s.payee_id, currency.clone()));
        }
        let label = result.label_micros.entry(currency.clone()).or_default();
        *label = label
            .checked_add(
                net.checked_sub(paid_out)
                    .ok_or_else(|| Error::Invalid("Label balance is too large.".into()))?,
            )
            .ok_or_else(|| Error::Invalid("Label balance is too large.".into()))?;
    }
    // Everyone with an entry not yet stated, up to the period's end.
    {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT payee_id, currency FROM ledger WHERE statement_id IS NULL AND on_date <= ?1",
        )?;
        for row in stmt.query_map([period_end], |r| Ok((r.get(0)?, r.get(1)?)))? {
            touched.insert(row?);
        }
    }
    for (payee_id, currency) in touched {
        let opening: i64 = tx
            .query_row(
                "SELECT closing_micros FROM statements s JOIN scoped_periods p ON p.id = s.royalty_period_id
                 WHERE s.payee_id = ?1 AND s.currency = ?2 ORDER BY p.period_end DESC LIMIT 1",
                params![payee_id, currency],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        check_scope(cat, &payee_id, &currency, period_end, opening, &attributed)?;
        let sum = |kinds: &str| -> rusqlite::Result<i64> {
            tx.query_row(
                &format!(
                    "SELECT coalesce(sum(amount_micros), 0) FROM ledger WHERE payee_id = ?1 AND currency = ?2
                     AND statement_id IS NULL AND on_date <= ?3 AND kind IN ({kinds})
                     AND NOT EXISTS (SELECT 1 FROM separate_royalties WHERE ledger_id=ledger.id)"
                ),
                params![payee_id, currency, period_end],
                |r| r.get(0),
            )
        };
        let earned = sum("'royalty'")?;
        let charged = sum("'advance', 'expense', 'adjustment'")?;
        let paid = sum("'payment'")?;
        let closing = [opening, earned, charged, paid]
            .into_iter()
            .try_fold(0i64, i64::checked_add)
            .ok_or_else(|| Error::Invalid("Closing balance is too large.".into()))?;
        let id = new_id();
        tx.execute(
            "INSERT INTO statements (id, royalty_period_id, payee_id, currency, opening_micros, earned_micros,
               charged_micros, paid_micros, closing_micros, issued_at, author,ties_even)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,1)",
            params![id, period_id, payee_id, currency, opening, earned, charged, paid, closing, at, cat.author()],
        )?;
        tx.execute(
            "UPDATE ledger SET statement_id = ?1 WHERE payee_id = ?2 AND currency = ?3 AND statement_id IS NULL AND on_date <= ?4",
            params![id, payee_id, currency, period_end],
        )?;
        // Check scope totals for overflow before committing any statement.
        separate_balances(cat, &payee_id, Some(&id))?;
        result.statements += 1;
    }
    cat.log("royalty_periods", &period_id, "close", Some(period_end))?;
    tx.commit()?;
    Ok(result)
}

pub fn statements(cat: &Catalogue, payee_id: Option<&str>) -> Result<Vec<Statement>> {
    let mut stmt = cat.conn().prepare(
        "SELECT s.id, p.period_start, p.period_end, s.payee_id, y.name, s.currency, s.opening_micros,
                s.earned_micros, s.charged_micros, s.paid_micros, s.closing_micros, s.issued_at,s.ties_even
         FROM statements s JOIN scoped_periods p ON p.id = s.royalty_period_id JOIN payees y ON y.id = s.payee_id
         WHERE ?1 IS NULL OR s.payee_id = ?1
         ORDER BY p.period_end DESC, y.name",
    )?;
    let mut rows = stmt
        .query_map([payee_id], |r| {
            Ok(Statement {
                id: r.get(0)?,
                period_start: r.get(1)?,
                period_end: r.get(2)?,
                payee_id: r.get(3)?,
                payee: r.get(4)?,
                currency: r.get(5)?,
                opening_micros: r.get(6)?,
                earned_micros: r.get(7)?,
                charged_micros: r.get(8)?,
                paid_micros: r.get(9)?,
                closing_micros: r.get(10)?,
                issued_at: r.get(11)?,
                separate: Vec::new(),
                ties_even: r.get(12)?,
                totals: {
                    let currency: String = r.get(5)?;
                    let even: bool = r.get(12)?;
                    [r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?]
                        .map(|n| display_money(n, &currency, even))
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for row in &mut rows {
        row.separate = separate_balances(cat, &row.payee_id, Some(&row.id))?;
    }
    Ok(rows)
}

pub(crate) fn eu(iso: &str) -> String {
    let p: Vec<&str> = iso.get(..10).unwrap_or(iso).split('-').collect();
    if p.len() == 3 {
        format!("{}-{}-{}", p[2], p[1], p[0])
    } else {
        iso.to_string()
    }
}

/// One release and store on an issued statement, as allocated when its period closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementLine {
    pub release: String,
    pub upc: String,
    pub store: String,
    pub units: i64,
    pub net_micros: i64,
    pub share_ppm: i64,
    pub amount_micros: i64,
}

pub fn statement_lines(cat: &Catalogue, statement_id: &str) -> Result<Vec<StatementLine>> {
    let mut stmt = cat.conn().prepare(
        "SELECT coalesce(l.release_title, r.title), coalesce(l.release_upc, r.upc), l.store, l.units, l.net_micros, l.share_ppm, l.amount_micros
         FROM ledger g JOIN royalty_lines l ON l.ledger_id = g.id JOIN releases r ON r.id = g.release_id
         WHERE g.statement_id = ?1 AND g.kind = 'royalty'
         ORDER BY 1, 2, l.net_micros DESC, l.store",
    )?;
    Ok(stmt
        .query_map([statement_id], |r| {
            Ok(StatementLine {
                release: r.get(0)?,
                upc: r.get(1)?,
                store: r.get(2)?,
                units: r.get(3)?,
                net_micros: r.get(4)?,
                share_ppm: r.get(5)?,
                amount_micros: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Exact display strings keep sub-cent sales and large integers intact across the JS bridge.
#[derive(Debug, Serialize)]
pub struct ReleaseBreakdown {
    pub release: String,
    pub upc: String,
    pub gross: Option<String>,
    pub basis: String,
    pub fee: Option<String>,
    pub net: String,
    pub percent: String,
    pub artist: String,
    pub terms: Option<String>,
}

fn detail_money(micros: i64, currency: &str) -> String {
    let n = micros.unsigned_abs();
    let sign = if micros < 0 { "-" } else { "" };
    let fraction = format!("{:06}", n % MICROS as u64);
    let places = fraction.trim_end_matches('0').len().max(2);
    format!(
        "{sign}{},{:.*} {currency}",
        n / MICROS as u64,
        places,
        fraction
    )
}

pub fn statement_breakdown(cat: &Catalogue, id: &str) -> Result<Vec<ReleaseBreakdown>> {
    // One royalty ledger entry per release, payee and applicable agreement. Never show a
    // partial gross as a total, or consult today's report profiles or splits.
    let mut stmt = cat.conn().prepare(
        "SELECT coalesce(l.release_title, r.title), coalesce(l.release_upc, r.upc),
                CASE WHEN count(l.gross_micros) = count(*) THEN sum(l.gross_micros) END,
                sum(l.derived_rows), sum(l.sale_count), sum(l.net_micros),
                l.share_ppm, g.amount_micros, g.currency,g.approved_terms
         FROM ledger g JOIN royalty_lines l ON l.ledger_id = g.id JOIN releases r ON r.id = g.release_id
         WHERE g.statement_id = ?1 AND g.kind = 'royalty'
         GROUP BY g.id ORDER BY 1, 2, g.id",
    )?;
    let mut rows = stmt.query([id])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let gross: Option<i64> = row.get(2)?;
        let derived: Option<i64> = row.get(3)?;
        let count: Option<i64> = row.get(4)?;
        let net: i64 = row.get(5)?;
        let currency: String = row.get(8)?;
        let money = |n| detail_money(n, &currency);
        let basis = if gross.is_none() {
            "Unknown"
        } else if derived == Some(0) {
            "Reported"
        } else if derived == count {
            "Derived"
        } else {
            "Reported + derived"
        };
        result.push(ReleaseBreakdown {
            release: row.get(0)?,
            upc: row.get(1)?,
            gross: gross.map(money),
            basis: basis.into(),
            fee: gross.map(|g| money(g - net)),
            net: money(net),
            percent: format_percent(row.get(6)?),
            artist: money(row.get(7)?),
            terms: row.get(9)?,
        });
    }
    Ok(result)
}

/// The statement as a PDF: summary, earnings per release and store, and charges.
pub fn statement_pdf(cat: &Catalogue, statement_id: &str) -> Result<Vec<u8>> {
    use crate::pdf::{Align, Doc, Face};
    let st = statements(cat, None)?
        .into_iter()
        .find(|s| s.id == statement_id)
        .ok_or_else(|| Error::NotFound("statement".into()))?;
    let labels: Vec<String> = cat.labels()?.into_iter().map(|l| l.name).collect();
    let mut d = Doc::new(
        &format!("Royalty statement {}", st.payee),
        &format!("{} · statement {}", labels.join(", "), &st.id[..8]),
    );
    d.heading("Royalty statement", 20.0);
    d.paragraph(
        Face::Regular,
        11.0,
        &format!(
            "{}\nPeriod {} to {}\nIssued {}",
            st.payee,
            eu(&st.period_start),
            eu(&st.period_end),
            eu(&st.issued_at)
        ),
    );
    d.space(8.0);
    d.rule();
    if !st.separate.is_empty() {
        d.heading("Advance balance", 13.0);
    }
    let money = |m: i64| display_money(m, &st.currency, st.ties_even);
    let cols = [(0.0, Align::Left), (483.0, Align::Right)];
    for (label, value) in [
        ("Opening balance", st.opening_micros),
        ("Royalties earned", st.earned_micros),
        ("Advances, expenses and adjustments", st.charged_micros),
        ("Payments", st.paid_micros),
    ] {
        d.row(
            &[(label, Face::Regular), (&money(value), Face::Mono)],
            &cols,
            10.5,
        );
    }
    d.rule();
    d.row(
        &[
            ("Closing balance", Face::Bold),
            (&money(st.closing_micros), Face::Mono),
        ],
        &cols,
        11.5,
    );
    if st.closing_micros < 0 {
        d.paragraph(Face::Regular, 9.5, "A negative balance is still to be recouped from future royalties. It is not a debt to repay.");
    }
    d.space(14.0);
    for scope in &st.separate {
        d.heading(&format!("Separate agreement · {}", scope.name), 13.0);
        for (label, total) in ["Opening balance", "Royalties earned", "Closing balance"]
            .iter()
            .zip(&scope.totals)
        {
            d.row(&[(label, Face::Regular), (total, Face::Mono)], &cols, 10.5);
        }
        d.space(14.0);
    }
    d.heading("Royalties by release", 13.0);
    let releases = statement_breakdown(cat, statement_id)?;
    if releases.is_empty() {
        d.paragraph(Face::Regular, 9.5, "No sales this period.");
    } else {
        d.paragraph(Face::Regular, 9.5, "Gross is reported or derived from the source fee. Distributor fee is gross less reported net. Both are unknown if any sale lacks gross and a rate.");
        for line in releases {
            d.paragraph(
                Face::Bold,
                10.0,
                &format!("{} ({})", line.release, line.upc),
            );
            d.paragraph(
                Face::Regular,
                9.5,
                &format!(
                    "Gross ({}) {}    Distributor fee {}\nReported net {}    Your share ({}%) {}",
                    line.basis,
                    line.gross.as_deref().unwrap_or("Unknown"),
                    line.fee.as_deref().unwrap_or("Unknown"),
                    line.net,
                    line.percent,
                    line.artist
                ),
            );
            if let Some(terms) = line.terms {
                d.paragraph(Face::Regular, 9., &terms);
            }
            d.space(5.0);
        }
        d.heading("Store detail", 12.0);
        for line in statement_lines(cat, statement_id)? {
            d.paragraph(
                Face::Regular,
                9.0,
                &format!(
                    "{} ({}) · {} · {} units · Net {} · Your share {}",
                    line.release,
                    line.upc,
                    line.store,
                    line.units,
                    detail_money(line.net_micros, &st.currency),
                    detail_money(line.amount_micros, &st.currency)
                ),
            );
        }
    }
    let charges: Vec<Entry> = entries(cat, &st.payee_id)?
        .into_iter()
        .filter(|e| e.statement_id.as_deref() == Some(statement_id) && e.kind != "royalty")
        .collect();
    if !charges.is_empty() {
        d.space(14.0);
        d.heading("Advances, expenses, adjustments and payments", 13.0);
        let ccols = [
            (0.0, Align::Left),
            (80.0, Align::Left),
            (160.0, Align::Left),
            (483.0, Align::Right),
        ];
        for e in charges {
            let what = format!(
                "{}{}",
                e.release.as_deref().unwrap_or(""),
                e.note
                    .as_deref()
                    .map(|n| format!(" · {n}"))
                    .unwrap_or_default()
            );
            d.row(
                &[
                    (&eu(&e.on_date), Face::Mono),
                    (&e.kind, Face::Regular),
                    (&what, Face::Regular),
                    (&money(e.amount_micros), Face::Mono),
                ],
                &ccols,
                9.0,
            );
        }
    }
    Ok(d.save())
}

// ---------------------------------------------------------------- payout runs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayoutItem {
    pub payee_id: String,
    pub payee: String,
    pub iban: Option<String>,
    pub amount_micros: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayoutRun {
    pub id: String,
    pub currency: String,
    pub minimum_micros: i64,
    pub created_at: String,
    pub approved_at: Option<String>,
    pub approved_by: Option<String>,
    pub items: Vec<PayoutItem>,
}

// A payment currently names only a payee and currency. Never use it to
// settle a particular agreement by inference.
fn require_single_balance(conn: &Connection, payee: &str, currency: &str) -> Result<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM ledger l JOIN separate_royalties x ON x.ledger_id=l.id
         WHERE l.payee_id=? AND l.currency=?)",
        params![payee, currency],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Invalid(
            "Separate signed balances require payment attribution.".into(),
        ));
    }
    Ok(())
}

/// What `payee` can be paid now in `currency`: the latest stated balance plus payments made
/// since, in whole cents.
fn due(conn: &Connection, payee_id: &str, currency: &str) -> Result<i64> {
    let closing: Option<i64> = conn
        .query_row(
            "SELECT s.closing_micros FROM statements s JOIN scoped_periods p ON p.id = s.royalty_period_id
             WHERE s.payee_id = ?1 AND s.currency = ?2 ORDER BY p.period_end DESC LIMIT 1",
            params![payee_id, currency],
            |r| r.get(0),
        )
        .optional()?;
    let Some(closing) = closing else {
        return Ok(0);
    };
    let paid_since: i64 = conn.query_row(
        "SELECT coalesce(sum(amount_micros), 0) FROM ledger WHERE payee_id = ?1 AND currency = ?2
         AND kind = 'payment' AND statement_id IS NULL",
        params![payee_id, currency],
        |r| r.get(0),
    )?;
    let due = closing + paid_since;
    Ok(due - due.rem_euclid(10_000))
}

/// Prepare a payout run: everyone whose latest stated balance in `currency`, less what was
/// paid since, is at least `minimum`. Nothing is paid until a person approves the run.
pub fn prepare_payout(cat: &Catalogue, currency: &str, minimum: &str) -> Result<PayoutRun> {
    let currency = currency.trim().to_uppercase();
    let minimum =
        parse_typed_amount(minimum).map_err(|e| Error::Invalid(format!("minimum: {e}")))?;
    if minimum < 0 {
        return Err(Error::Invalid("minimum: an amount of 0 or more".into()));
    }
    // Takes the write lock first, so two app windows can't both open a run for one currency.
    let tx = Transaction::new_unchecked(cat.conn(), TransactionBehavior::Immediate)?;
    let open: i64 = tx.query_row(
        "SELECT count(*) FROM payout_runs WHERE approved_at IS NULL AND currency = ?1",
        [&currency],
        |r| r.get(0),
    )?;
    if open > 0 {
        return Err(Error::Invalid(
            "approve or discard the open payout run first".into(),
        ));
    }
    let payees: Vec<String> = {
        let mut stmt =
            tx.prepare("SELECT DISTINCT payee_id FROM statements WHERE currency = ?1")?;
        stmt.query_map([&currency], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let id = new_id();
    tx.execute(
        "INSERT INTO payout_runs (id, currency, minimum_micros, created_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, currency, minimum, now(), cat.author()],
    )?;
    for payee_id in payees {
        let due = due(&tx, &payee_id, &currency)?;
        if due > 0 && due >= minimum {
            require_single_balance(&tx, &payee_id, &currency)?;
            tx.execute(
                "INSERT INTO payout_items (run_id, payee_id, amount_micros) VALUES (?1, ?2, ?3)",
                params![id, payee_id, due],
            )?;
        }
    }
    cat.log("payout_runs", &id, "prepare", Some(&currency))?;
    tx.commit()?;
    payout_run(cat, &id)
}

pub fn payout_run(cat: &Catalogue, id: &str) -> Result<PayoutRun> {
    let mut run = cat
        .conn()
        .query_row(
            "SELECT id, currency, minimum_micros, created_at, approved_at, approved_by FROM payout_runs WHERE id = ?1",
            [id],
            |r| {
                Ok(PayoutRun {
                    id: r.get(0)?,
                    currency: r.get(1)?,
                    minimum_micros: r.get(2)?,
                    created_at: r.get(3)?,
                    approved_at: r.get(4)?,
                    approved_by: r.get(5)?,
                    items: Vec::new(),
                })
            },
        )
        .optional()?
        .ok_or_else(|| Error::NotFound("payout run".into()))?;
    let mut stmt = cat.conn().prepare(
        "SELECT i.payee_id, p.name, p.iban, i.amount_micros FROM payout_items i JOIN payees p ON p.id = i.payee_id
         WHERE i.run_id = ?1 ORDER BY p.name",
    )?;
    run.items = stmt
        .query_map([id], |r| {
            Ok(PayoutItem {
                payee_id: r.get(0)?,
                payee: r.get(1)?,
                iban: r.get(2)?,
                amount_micros: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(run)
}

pub fn payout_runs(cat: &Catalogue) -> Result<Vec<PayoutRun>> {
    let mut stmt = cat
        .conn()
        .prepare("SELECT id FROM payout_runs ORDER BY created_at DESC")?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.iter().map(|id| payout_run(cat, id)).collect()
}

pub fn discard_payout(cat: &Catalogue, id: &str) -> Result<()> {
    let n = cat.conn().execute(
        "DELETE FROM payout_runs WHERE id = ?1 AND approved_at IS NULL",
        [id],
    )?;
    if n == 0 {
        return Err(Error::Invalid(
            "only a run that hasn't been approved can be discarded".into(),
        ));
    }
    cat.log("payout_runs", id, "discard", None)
}

/// A text field a spreadsheet would read as a formula.
fn formula_like(v: &str) -> bool {
    v.starts_with(['=', '+', '-', '@', '\t', '\r'])
}

/// Approve a run: records each payment in the ledger and returns the payment file (CSV) for
/// the bank or payout provider. Every payee needs an IBAN first. LabelKit sends no money.
pub fn approve_payout(
    cat: &Catalogue,
    id: &str,
    approver: &str,
    reference: &str,
) -> Result<String> {
    approve_payout_at(cat, id, approver, reference, &now())
}

/// [`approve_payout`] at a given time (RFC 3339); the payments are dated that day.
pub fn approve_payout_at(
    cat: &Catalogue,
    id: &str,
    approver: &str,
    reference: &str,
    at: &str,
) -> Result<String> {
    let approver = approver.trim();
    if approver.is_empty() {
        return Err(Error::Invalid("type your name to approve".into()));
    }
    let reference = reference.trim();
    if formula_like(reference) {
        return Err(Error::Invalid(
            "the reference can't start with =, +, -, @ (a spreadsheet would read it as a formula)"
                .into(),
        ));
    }
    let today = at
        .get(..10)
        .filter(|d| valid_date(d).is_some())
        .ok_or_else(|| Error::Invalid("approval time".into()))?;
    let tx = Transaction::new_unchecked(cat.conn(), TransactionBehavior::Immediate)?;
    // Claim the run first: of two approvals, only one finds it still open.
    let claimed = tx.execute(
        "UPDATE payout_runs SET approved_at = ?2, approved_by = ?3 WHERE id = ?1 AND approved_at IS NULL",
        params![id, at, approver],
    )?;
    if claimed == 0 {
        payout_run(cat, id)?;
        return Err(Error::Invalid("this run is already approved".into()));
    }
    let run = payout_run(cat, id)?;
    if run.items.is_empty() {
        return Err(Error::Invalid("this run pays nobody".into()));
    }
    for item in &run.items {
        require_single_balance(&tx, &item.payee_id, &run.currency)?;
        let now_due = due(&tx, &item.payee_id, &run.currency)?;
        if now_due != item.amount_micros {
            return Err(Error::Invalid(format!(
                "{} is now owed {}, not {}: balances changed since this run was prepared. Discard it and prepare a new one",
                item.payee,
                format_money(now_due, &run.currency),
                format_money(item.amount_micros, &run.currency)
            )));
        }
    }
    let missing: Vec<&str> = run
        .items
        .iter()
        .filter(|i| i.iban.is_none())
        .map(|i| i.payee.as_str())
        .collect();
    if !missing.is_empty() {
        return Err(Error::Invalid(format!(
            "add an IBAN for {}",
            missing.join(", ")
        )));
    }
    if let Some(i) = run.items.iter().find(|i| formula_like(&i.payee)) {
        return Err(Error::Invalid(format!(
            "rename payee \"{}\": a name starting with =, +, -, @ would be read as a formula",
            i.payee
        )));
    }
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(["name", "iban", "amount", "currency", "reference"])
        .map_err(|e| Error::Invalid(e.to_string()))?;
    for item in &run.items {
        tx.execute(
            "INSERT INTO ledger (id, payee_id, kind, amount_micros, currency, note, on_date, at, author)
             VALUES (?1, ?2, 'payment', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![new_id(), item.payee_id, -item.amount_micros, run.currency, format!("payout run {}", &run.id[..8]), today, at, approver],
        )?;
        let cents = item.amount_micros / 10_000;
        w.write_record([
            item.payee.as_str(),
            item.iban.as_deref().unwrap_or_default(),
            &format!("{}.{:02}", cents / 100, cents % 100),
            run.currency.as_str(),
            reference,
        ])
        .map_err(|e| Error::Invalid(e.to_string()))?;
    }
    let file = String::from_utf8(w.into_inner().map_err(|e| Error::Invalid(e.to_string()))?)
        .map_err(|e| Error::Invalid(e.to_string()))?;
    tx.execute(
        "UPDATE payout_runs SET payment_file = ?2 WHERE id = ?1",
        params![id, file],
    )?;
    cat.log("payout_runs", id, "approve", Some(approver))?;
    tx.commit()?;
    Ok(file)
}

/// The payment file of an approved run, to save it again. Payments are not booked again.
pub fn payment_file(cat: &Catalogue, id: &str) -> Result<String> {
    cat.conn()
        .query_row(
            "SELECT payment_file FROM payout_runs WHERE id = ?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound("payout run".into()))?
        .ok_or_else(|| Error::Invalid("this run hasn't been approved".into()))
}

/// Write a file next to nothing else: a small helper for the app's save dialogs.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_and_money() {
        assert_eq!(parse_amount("1,234.56", '.'), Some(1_234_560_000));
        assert_eq!(parse_amount("1.234,56", ','), Some(1_234_560_000));
        assert_eq!(parse_amount("-0.0043215", '.'), Some(-4_322));
        assert_eq!(parse_amount("(12.50)", '.'), Some(-12_500_000));
        assert_eq!(parse_amount("€ 12", '.'), Some(12_000_000));
        assert_eq!(parse_amount(".5", '.'), Some(500_000));
        assert_eq!(parse_amount("abc", '.'), None);
        assert_eq!(parse_amount("1.2.3", '.'), None);
        assert_eq!(parse_amount("1e3", '.'), None);
        assert_eq!(parse_amount("12.34.56", '.'), None);
        assert_eq!(parse_amount("1,23.4", '.'), None);
        assert_eq!(parse_amount("1 234,56", ','), Some(1_234_560_000));
        assert_eq!(parse_amount("12 EUR", '.'), Some(12_000_000));
        assert_eq!(parse_amount("-", '.'), None);
        assert_eq!(parse_typed_amount("1.234,56"), Ok(1_234_560_000));
        assert_eq!(parse_typed_amount("1,234.56"), Ok(1_234_560_000));
        assert_eq!(parse_typed_amount("250,5"), Ok(250_500_000));
        assert!(parse_typed_amount("1.234").is_err(), "ambiguous");
        assert_eq!(sniff_delimiter("Store,\"Net | EUR | paid\",UPC\n"), b',');
        assert_eq!(sniff_delimiter("a;b;c\n"), b';');
        assert_eq!(format_money(1_234_565_000, "EUR"), "1.234,56 EUR");
        assert_eq!(format_money(-4_322, "EUR"), "0,00 EUR");
        assert_eq!(format_money(-250_000_000, "USD"), "-250,00 USD");
        assert_eq!(share(1_000_001, 500_000), 500_000);
        assert_eq!(share(-3, 500_000), -2);
        assert_eq!(parse_percent("12,5%"), Some(125_000));
        assert_eq!(parse_percent("100"), Some(1_000_000));
        assert_eq!(parse_percent("0"), None);
        assert_eq!(parse_percent("101"), None);
        assert_eq!(format_percent(125_000), "12.5");
        assert!(valid_iban("NL91 ABNA 0417 1643 00").is_some());
        assert!(valid_iban("NL91ABNA0417164301").is_none());
    }
}
