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

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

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
    currency TEXT NOT NULL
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
CREATE TABLE payout_runs (
    id TEXT PRIMARY KEY,
    currency TEXT NOT NULL,
    minimum_micros INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    approved_at TEXT,
    approved_by TEXT,
    author TEXT NOT NULL
);
CREATE TABLE payout_items (
    run_id TEXT NOT NULL REFERENCES payout_runs(id) ON DELETE CASCADE,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    amount_micros INTEGER NOT NULL CHECK (amount_micros > 0),
    PRIMARY KEY (run_id, payee_id)
);
"#;

pub const MICROS: i64 = 1_000_000;

// ---------------------------------------------------------------- money

/// Parse an amount as a report writes it: "1,234.56", "1.234,56", "-0.004321", "€ 12".
/// `decimal` is the report's decimal separator.
pub fn parse_amount(raw: &str, decimal: char) -> Option<i64> {
    let thousands = if decimal == ',' { '.' } else { ',' };
    let mut s: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != thousands && *c != '\'')
        .filter(|c| c.is_ascii_digit() || *c == decimal || *c == '-' || *c == '(' || *c == ')')
        .collect();
    let mut negative = false;
    if s.starts_with('(') && s.ends_with(')') {
        negative = true;
        s = s[1..s.len() - 1].to_string();
    }
    if let Some(rest) = s.strip_prefix('-') {
        negative = !negative;
        s = rest.to_string();
    }
    if s.is_empty() || s.contains('-') || s.contains('(') {
        return None;
    }
    let (whole, frac) = s.split_once(decimal).unwrap_or((&s, ""));
    if whole.is_empty() && frac.is_empty() || frac.contains(decimal) {
        return None;
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    // Round half away from zero at the sixth decimal.
    let digits: Vec<u32> = frac
        .chars()
        .map(|c| c.to_digit(10))
        .collect::<Option<_>>()?;
    let mut micros: i64 = 0;
    for i in 0..6 {
        micros = micros * 10 + i64::from(digits.get(i).copied().unwrap_or(0));
    }
    if digits.get(6).is_some_and(|d| *d >= 5) {
        micros += 1;
    }
    let total = whole.checked_mul(MICROS)?.checked_add(micros)?;
    Some(if negative { -total } else { total })
}

/// "1.234,56 EUR": two decimals, European separators, rounded half away from zero.
pub fn format_money(micros: i64, currency: &str) -> String {
    let cents = (micros.abs() + 5_000) / 10_000;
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
    let first = text.lines().next().unwrap_or("");
    b",;\t|"
        .iter()
        .copied()
        .max_by_key(|d| first.matches(char::from(*d)).count())
        .unwrap_or(b',')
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
    for (isrc, upc, store, territory, units, net, currency) in &rows {
        let (release_id, recording_id) = match_sale(cat, isrc.as_deref(), upc.as_deref())?;
        if release_id.is_some() {
            out.matched += 1;
        } else {
            out.unmatched += 1;
        }
        *out.totals.entry(currency.clone()).or_default() += net;
        tx.execute(
            "INSERT INTO sales (report_id, isrc, upc, release_id, recording_id, store, territory, units, net_micros, currency)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![report_id, isrc, upc, release_id, recording_id, store, territory, units, net, currency],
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
    let rows: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = cat.conn().prepare(
            "SELECT s.id, s.isrc, s.upc FROM sales s JOIN sales_reports r ON r.id = s.report_id
             WHERE s.release_id IS NULL AND r.royalty_period_id IS NULL",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut fixed = 0;
    for (id, isrc, upc) in rows {
        let (release, recording) = match_sale(cat, isrc.as_deref(), upc.as_deref())?;
        if release.is_some() {
            cat.conn().execute(
                "UPDATE sales SET release_id = ?2, recording_id = ?3 WHERE id = ?1",
                params![id, release, recording],
            )?;
            fixed += 1;
        }
    }
    cat.conn().execute(
        "UPDATE sales_reports SET unmatched = (SELECT count(*) FROM sales s WHERE s.report_id = sales_reports.id AND s.release_id IS NULL)
         WHERE royalty_period_id IS NULL",
        [],
    )?;
    Ok(fixed)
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
                payee: payee(cat, &id)?,
                releases,
            })
        })
        .collect()
}

/// Ledger balance per currency, including entries not yet on a statement.
pub fn balances(cat: &Catalogue, payee_id: &str) -> Result<BTreeMap<String, i64>> {
    let mut stmt = cat.conn().prepare(
        "SELECT currency, sum(amount_micros) FROM ledger WHERE payee_id = ?1 GROUP BY currency",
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
    cat.log("royalty_splits", release_id, "upsert", Some(&payee_id))
}

pub fn remove_split(cat: &Catalogue, release_id: &str, payee_id: &str) -> Result<()> {
    cat.conn().execute(
        "DELETE FROM royalty_splits WHERE release_id = ?1 AND payee_id = ?2",
        params![release_id, payee_id],
    )?;
    cat.log("royalty_splits", release_id, "delete", Some(payee_id))
}

pub fn format_percent(ppm: i64) -> String {
    let s = format!("{:.4}", ppm as f64 / 10_000.0);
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

/// Record an advance or a recoupable expense charged to a payee, or a manual adjustment.
/// `amount` is typed as a positive sum; advances and expenses are owed by the payee.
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
    payee(cat, payee_id)?;
    if let Some(r) = release_id {
        cat.release(r)?;
    }
    let currency = currency.trim().to_uppercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(Error::Invalid(
            "currency: a three-letter code such as EUR".into(),
        ));
    }
    valid_date(on_date).ok_or_else(|| Error::Invalid("date: DD-MM-YYYY".into()))?;
    let value = parse_amount(
        amount,
        if amount.contains(',') && !amount.contains('.') {
            ','
        } else {
            '.'
        },
    )
    .ok_or_else(|| Error::Invalid("amount: a number such as 250 or 250,00".into()))?;
    let signed = match kind {
        "advance" | "expense" => {
            if value <= 0 {
                return Err(Error::Invalid(
                    "enter the advance or expense as a positive amount".into(),
                ));
            }
            -value
        }
        "adjustment" => value,
        _ => {
            return Err(Error::Invalid(
                "entry: advance, expense or adjustment".into(),
            ));
        }
    };
    let id = new_id();
    cat.conn().execute(
        "INSERT INTO ledger (id, payee_id, release_id, kind, amount_micros, currency, note, on_date, at, author)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, payee_id, release_id, kind, signed, currency, note.map(str::trim).filter(|n| !n.is_empty()), on_date, now(), cat.author()],
    )?;
    cat.log("ledger", &id, "insert", Some(kind))?;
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodResult {
    pub period_id: String,
    pub reports: usize,
    pub statements: usize,
    /// Net receipts with no payee share, per currency: the label's part and unmatched rows.
    pub label_micros: BTreeMap<String, i64>,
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
    let last: Option<String> =
        cat.conn()
            .query_row("SELECT max(period_end) FROM royalty_periods", [], |r| {
                r.get(0)
            })?;
    if let Some(last) = last
        && period_end <= last.as_str()
    {
        return Err(Error::Invalid(format!(
            "statements already run up to {last}; the next period must end later"
        )));
    }
    let tx = cat.conn().unchecked_transaction()?;
    let period_id = new_id();
    let at = now();
    tx.execute(
        "INSERT INTO royalty_periods (id, period_start, period_end, closed_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![period_id, period_start, period_end, at, cat.author()],
    )?;
    let reports = tx.execute(
        "UPDATE sales_reports SET royalty_period_id = ?1 WHERE royalty_period_id IS NULL AND period_end <= ?2",
        params![period_id, period_end],
    )?;

    // Net receipts per release and currency for this period.
    let mut income: BTreeMap<(Option<String>, String), i64> = BTreeMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT s.release_id, s.currency, sum(s.net_micros) FROM sales s
             JOIN sales_reports r ON r.id = s.report_id WHERE r.royalty_period_id = ?1
             GROUP BY s.release_id, s.currency",
        )?;
        for row in stmt.query_map([&period_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
            let (release, currency, net): (Option<String>, String, i64) = row?;
            income.insert((release, currency), net);
        }
    }
    let mut result = PeriodResult {
        period_id: period_id.clone(),
        reports,
        ..Default::default()
    };
    let mut touched: BTreeSet<(String, String)> = BTreeSet::new();
    for ((release, currency), net) in &income {
        let mut paid_out = 0;
        if let Some(release) = release {
            for s in splits(cat, release)? {
                let amount = share(*net, s.share_ppm);
                if amount == 0 {
                    continue;
                }
                paid_out += amount;
                tx.execute(
                    "INSERT INTO ledger (id, payee_id, release_id, kind, amount_micros, currency, note, on_date, at, author)
                     VALUES (?1, ?2, ?3, 'royalty', ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![new_id(), s.payee_id, release, amount, currency,
                        format!("{}% of {}", format_percent(s.share_ppm), format_money(*net, currency)),
                        period_end, at, cat.author()],
                )?;
                touched.insert((s.payee_id, currency.clone()));
            }
        }
        *result.label_micros.entry(currency.clone()).or_default() += net - paid_out;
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
                "SELECT closing_micros FROM statements s JOIN royalty_periods p ON p.id = s.royalty_period_id
                 WHERE s.payee_id = ?1 AND s.currency = ?2 ORDER BY p.period_end DESC LIMIT 1",
                params![payee_id, currency],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let sum = |kinds: &str| -> rusqlite::Result<i64> {
            tx.query_row(
                &format!(
                    "SELECT coalesce(sum(amount_micros), 0) FROM ledger WHERE payee_id = ?1 AND currency = ?2
                     AND statement_id IS NULL AND on_date <= ?3 AND kind IN ({kinds})"
                ),
                params![payee_id, currency, period_end],
                |r| r.get(0),
            )
        };
        let earned = sum("'royalty'")?;
        let charged = sum("'advance', 'expense', 'adjustment'")?;
        let paid = sum("'payment'")?;
        let closing = opening + earned + charged + paid;
        let id = new_id();
        tx.execute(
            "INSERT INTO statements (id, royalty_period_id, payee_id, currency, opening_micros, earned_micros,
               charged_micros, paid_micros, closing_micros, issued_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![id, period_id, payee_id, currency, opening, earned, charged, paid, closing, at, cat.author()],
        )?;
        tx.execute(
            "UPDATE ledger SET statement_id = ?1 WHERE payee_id = ?2 AND currency = ?3 AND statement_id IS NULL AND on_date <= ?4",
            params![id, payee_id, currency, period_end],
        )?;
        result.statements += 1;
    }
    cat.log("royalty_periods", &period_id, "close", Some(period_end))?;
    tx.commit()?;
    Ok(result)
}

pub fn statements(cat: &Catalogue, payee_id: Option<&str>) -> Result<Vec<Statement>> {
    let mut stmt = cat.conn().prepare(
        "SELECT s.id, p.period_start, p.period_end, s.payee_id, y.name, s.currency, s.opening_micros,
                s.earned_micros, s.charged_micros, s.paid_micros, s.closing_micros, s.issued_at
         FROM statements s JOIN royalty_periods p ON p.id = s.royalty_period_id JOIN payees y ON y.id = s.payee_id
         WHERE ?1 IS NULL OR s.payee_id = ?1
         ORDER BY p.period_end DESC, y.name",
    )?;
    Ok(stmt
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
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn eu(iso: &str) -> String {
    let p: Vec<&str> = iso.get(..10).unwrap_or(iso).split('-').collect();
    if p.len() == 3 {
        format!("{}-{}-{}", p[2], p[1], p[0])
    } else {
        iso.to_string()
    }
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
    let money = |m: i64| format_money(m, &st.currency);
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
    d.heading("Royalties by release and store", 13.0);
    let mut stmt = cat.conn().prepare(
        "SELECT r.title, r.upc, s.store, sum(s.units), sum(s.net_micros), sp.share_ppm
         FROM sales s JOIN sales_reports rep ON rep.id = s.report_id
         JOIN statements st ON st.royalty_period_id = rep.royalty_period_id
         JOIN releases r ON r.id = s.release_id
         JOIN royalty_splits sp ON sp.release_id = s.release_id AND sp.payee_id = st.payee_id
         WHERE st.id = ?1 AND s.currency = st.currency
         GROUP BY r.id, s.store ORDER BY r.title, sum(s.net_micros) DESC",
    )?;
    let rows: Vec<(String, String, String, i64, i64, i64)> = stmt
        .query_map([statement_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let tcols = [
        (0.0, Align::Left),
        (250.0, Align::Left),
        (330.0, Align::Right),
        (410.0, Align::Right),
        (483.0, Align::Right),
    ];
    d.row(
        &[
            ("Release", Face::Bold),
            ("Store", Face::Bold),
            ("Units", Face::Bold),
            ("Net", Face::Bold),
            ("Your share", Face::Bold),
        ],
        &tcols,
        9.5,
    );
    if rows.is_empty() {
        d.paragraph(Face::Regular, 9.5, "No sales this period.");
    }
    for (title, upc, store, units, net, ppm) in &rows {
        let name = format!("{title} ({upc})");
        let name: String = name.chars().take(44).collect();
        d.row(
            &[
                (&name, Face::Regular),
                (store, Face::Regular),
                (&units.to_string(), Face::Mono),
                (&money(*net), Face::Mono),
                (&money(share(*net, *ppm)), Face::Mono),
            ],
            &tcols,
            9.0,
        );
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
            let what: String = what.chars().take(52).collect();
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

/// Prepare a payout run: everyone whose latest stated balance in `currency`, less what was
/// paid since, is at least `minimum`. Nothing is paid until a person approves the run.
pub fn prepare_payout(cat: &Catalogue, currency: &str, minimum: &str) -> Result<PayoutRun> {
    let currency = currency.trim().to_uppercase();
    let minimum = parse_amount(
        minimum,
        if minimum.contains(',') && !minimum.contains('.') {
            ','
        } else {
            '.'
        },
    )
    .filter(|m| *m >= 0)
    .ok_or_else(|| Error::Invalid("minimum: an amount such as 50".into()))?;
    let open: i64 = cat.conn().query_row(
        "SELECT count(*) FROM payout_runs WHERE approved_at IS NULL AND currency = ?1",
        [&currency],
        |r| r.get(0),
    )?;
    if open > 0 {
        return Err(Error::Invalid(
            "approve or discard the open payout run first".into(),
        ));
    }
    let mut candidates = Vec::new();
    {
        let mut stmt = cat.conn().prepare(
            "SELECT s.payee_id, s.closing_micros, p.period_end FROM statements s
             JOIN royalty_periods p ON p.id = s.royalty_period_id
             WHERE s.currency = ?1 AND p.period_end = (
               SELECT max(p2.period_end) FROM statements s2 JOIN royalty_periods p2 ON p2.id = s2.royalty_period_id
               WHERE s2.payee_id = s.payee_id AND s2.currency = s.currency)",
        )?;
        for row in stmt.query_map([&currency], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })? {
            candidates.push(row?);
        }
    }
    let tx = cat.conn().unchecked_transaction()?;
    let id = new_id();
    tx.execute(
        "INSERT INTO payout_runs (id, currency, minimum_micros, created_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, currency, minimum, now(), cat.author()],
    )?;
    for (payee_id, closing, _) in candidates {
        let paid_since: i64 = tx.query_row(
            "SELECT coalesce(sum(amount_micros), 0) FROM ledger WHERE payee_id = ?1 AND currency = ?2
             AND kind = 'payment' AND statement_id IS NULL",
            params![payee_id, currency],
            |r| r.get(0),
        )?;
        let due = closing + paid_since;
        // Payouts are whole cents.
        let due = due - due.rem_euclid(10_000);
        if due > 0 && due >= minimum {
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

/// Approve a run: records each payment in the ledger and returns the payment file (CSV) for
/// the bank or payout provider. Every payee needs an IBAN first. LabelKit sends no money.
pub fn approve_payout(
    cat: &Catalogue,
    id: &str,
    approver: &str,
    reference: &str,
) -> Result<String> {
    let run = payout_run(cat, id)?;
    if run.approved_at.is_some() {
        return Err(Error::Invalid("this run is already approved".into()));
    }
    if run.items.is_empty() {
        return Err(Error::Invalid("this run pays nobody".into()));
    }
    let approver = approver.trim();
    if approver.is_empty() {
        return Err(Error::Invalid("type your name to approve".into()));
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
    let tx = cat.conn().unchecked_transaction()?;
    let at = now();
    let today = &at[..10];
    let mut csv = String::from("name,iban,amount,currency,reference\n");
    for item in &run.items {
        tx.execute(
            "INSERT INTO ledger (id, payee_id, kind, amount_micros, currency, note, on_date, at, author)
             VALUES (?1, ?2, 'payment', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![new_id(), item.payee_id, -item.amount_micros, run.currency, format!("payout run {}", &run.id[..8]), today, at, approver],
        )?;
        let cents = item.amount_micros / 10_000;
        let field = |v: &str| {
            if v.contains([',', '"', '\n']) {
                format!("\"{}\"", v.replace('"', "\"\""))
            } else {
                v.to_string()
            }
        };
        csv.push_str(&format!(
            "{},{},{}.{:02},{},{}\n",
            field(&item.payee),
            item.iban.as_deref().unwrap_or_default(),
            cents / 100,
            cents % 100,
            run.currency,
            field(reference.trim())
        ));
    }
    tx.execute(
        "UPDATE payout_runs SET approved_at = ?2, approved_by = ?3 WHERE id = ?1",
        params![id, at, approver],
    )?;
    cat.log("payout_runs", id, "approve", Some(approver))?;
    tx.commit()?;
    Ok(csv)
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
        assert_eq!(format_money(1_234_565_000, "EUR"), "1.234,57 EUR");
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
