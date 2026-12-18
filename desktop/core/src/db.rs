//! The local catalogue: one SQLite file per label group, on the user's machine.
//!
//! Every row carries `updated_at` and `author`, and every write is logged in `changes`, so the
//! Turso sync planned in labelkit 0064 can plug in later without reshaping the data.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::checks::CheckReport;
use crate::model::*;
use crate::{Error, Result};

/// A free position a track waits in while two tracks swap places.
const PARKED: i64 = i32::MAX as i64;

/// Schema version; each step in `MIGRATIONS` moves it up by one.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE labels (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    ddex_party_id TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE parties (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    match_key TEXT NOT NULL UNIQUE,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE recordings (
    id TEXT PRIMARY KEY,
    isrc TEXT NOT NULL UNIQUE CHECK (isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    title TEXT NOT NULL,
    version_title TEXT,
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms > 0),
    genre TEXT,
    subgenre TEXT,
    ai_use TEXT CHECK (ai_use IS NULL OR ai_use IN ('none', 'partly', 'all')),
    recording_type TEXT,
    parental_warning TEXT,
    display_artist_name TEXT,
    metadata_language TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE releases (
    id TEXT PRIMARY KEY,
    label_id TEXT NOT NULL REFERENCES labels(id),
    upc TEXT NOT NULL UNIQUE CHECK (length(upc) IN (12, 13) AND upc NOT GLOB '*[^0-9]*'),
    catalog_number TEXT,
    title TEXT NOT NULL,
    version_title TEXT,
    release_type TEXT NOT NULL CHECK (release_type IN ('single', 'ep', 'album', 'compilation')),
    release_date TEXT,
    original_release_date TEXT,
    genre TEXT,
    subgenre TEXT,
    parental_warning TEXT,
    display_artist_name TEXT,
    metadata_language TEXT,
    p_line_year INTEGER,
    p_line_text TEXT,
    c_line_year INTEGER,
    c_line_text TEXT,
    locked_at TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE INDEX releases_date_idx ON releases(release_date);
CREATE TABLE release_tracks (
    release_id TEXT NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    recording_id TEXT NOT NULL REFERENCES recordings(id),
    disc INTEGER NOT NULL CHECK (disc > 0),
    position INTEGER NOT NULL CHECK (position > 0),
    PRIMARY KEY (release_id, disc, position)
);
CREATE INDEX release_tracks_recording_idx ON release_tracks(recording_id);
CREATE TABLE credits (
    id TEXT PRIMARY KEY,
    recording_id TEXT REFERENCES recordings(id) ON DELETE CASCADE,
    release_id TEXT REFERENCES releases(id) ON DELETE CASCADE,
    party_id TEXT NOT NULL REFERENCES parties(id),
    role TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    approved INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    CHECK ((recording_id IS NULL) <> (release_id IS NULL))
);
CREATE UNIQUE INDEX credits_recording_key ON credits(recording_id, party_id, role) WHERE recording_id IS NOT NULL;
CREATE UNIQUE INDEX credits_release_key ON credits(release_id, party_id, role) WHERE release_id IS NOT NULL;
CREATE TABLE assets (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('recording', 'release')),
    owner_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('master', 'artwork')),
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    report TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    author TEXT NOT NULL,
    UNIQUE (owner_kind, owner_id, kind)
);
CREATE TABLE changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    author TEXT NOT NULL,
    table_name TEXT NOT NULL,
    row_id TEXT NOT NULL,
    op TEXT NOT NULL,
    detail TEXT
);
"#,
    crate::royalties::MIGRATION,
    // Delivery fields (EPSILON-262): ℗ and © lines on recordings, deal terms per release, and the
    // cover's size and format next to its path and hash. Additive only; existing rows keep NULLs,
    // and attached files get their size and format back from the stored check report.
    r#"
ALTER TABLE recordings ADD COLUMN p_line_year INTEGER;
ALTER TABLE recordings ADD COLUMN p_line_text TEXT;
ALTER TABLE recordings ADD COLUMN c_line_year INTEGER;
ALTER TABLE recordings ADD COLUMN c_line_text TEXT;
ALTER TABLE releases ADD COLUMN deal_territories TEXT;
ALTER TABLE releases ADD COLUMN deal_start_date TEXT;
ALTER TABLE releases ADD COLUMN deal_commercial_models TEXT;
ALTER TABLE assets ADD COLUMN width INTEGER;
ALTER TABLE assets ADD COLUMN height INTEGER;
ALTER TABLE assets ADD COLUMN format TEXT;
UPDATE assets SET
    width = json_extract(report, '$.width'),
    height = json_extract(report, '$.height'),
    format = json_extract(report, '$.format')
WHERE json_valid(report);
"#,
    // Snapshot the source calculation at import and the release breakdown at close.
    // NULL keeps earlier reports and statements explicitly unknown.
    r#"
ALTER TABLE sales ADD COLUMN gross_micros INTEGER;
ALTER TABLE sales ADD COLUMN fee_ppm INTEGER CHECK (fee_ppm BETWEEN 0 AND 999999);
ALTER TABLE royalty_lines ADD COLUMN gross_micros INTEGER;
ALTER TABLE royalty_lines ADD COLUMN derived_rows INTEGER;
ALTER TABLE royalty_lines ADD COLUMN sale_count INTEGER;
ALTER TABLE royalty_lines ADD COLUMN release_title TEXT;
ALTER TABLE royalty_lines ADD COLUMN release_upc TEXT;
"#,
    crate::contracts::MIGRATION,
    crate::contracts::signing::MIGRATION,
    crate::contracts::approval::MIGRATION,
    // Older builds do not check for a newer user_version. Make both their close
    // and statement/PDF queries fail before they can omit approved terms.
    r#"
ALTER TABLE royalty_periods RENAME TO statement_periods;
CREATE INDEX sales_period_idx ON sales(royalty_period_id);
CREATE INDEX changes_row_idx ON changes(table_name, row_id);
"#,
    crate::contracts::sheets::MIGRATION,
    crate::contracts::sheets::CONFIRMATION,
    r#"
CREATE TABLE recoupment_labels (
    label_id TEXT PRIMARY KEY REFERENCES labels(id)
) STRICT;
ALTER TABLE statements ADD COLUMN ties_even INTEGER NOT NULL DEFAULT 0;
-- Clients unaware of the scope checks cannot issue new statements.
CREATE TRIGGER require_statement_policy BEFORE INSERT ON statements WHEN NEW.ties_even != 1
BEGIN SELECT RAISE(ABORT, 'Update LabelKit before closing statements'); END;
"#,
    // Older builds must not close, render or pay a statement as one net balance.
    r#"
ALTER TABLE statement_periods RENAME TO scoped_periods;
CREATE TABLE separate_royalties (
    ledger_id TEXT PRIMARY KEY REFERENCES ledger(id),
    original_draft TEXT NOT NULL REFERENCES royalty_approvals(draft),
    scope_name TEXT NOT NULL
) STRICT;
CREATE TRIGGER separate_issued BEFORE INSERT ON separate_royalties
WHEN NOT EXISTS (
    SELECT 1 FROM ledger l JOIN royalty_approvals a ON a.draft=NEW.original_draft
    WHERE l.id=NEW.ledger_id AND l.statement_id IS NULL AND l.kind='royalty'
      AND l.release_id=a.release_id AND l.payee_id=a.payee_id AND l.approved_terms IS NOT NULL
      AND l.currency=json_extract(a.review,'$.currency')
      AND json_extract(a.review,'$.evidence') IS NULL
)
BEGIN SELECT RAISE(ABORT,'Independent earnings require signed scope'); END;
CREATE TRIGGER freeze_separate_ledger BEFORE UPDATE ON ledger
WHEN OLD.statement_id IS NOT NULL AND EXISTS(
    SELECT 1 FROM separate_royalties WHERE ledger_id=OLD.id
)
BEGIN SELECT RAISE(ABORT,'Immutable issued independent earnings'); END;
CREATE TRIGGER separate_no_edit BEFORE UPDATE ON separate_royalties
BEGIN SELECT RAISE(ABORT,'Immutable royalty scope'); END;
CREATE TRIGGER separate_no_delete BEFORE DELETE ON separate_royalties
BEGIN SELECT RAISE(ABORT,'Immutable royalty scope'); END;
"#,
];

/// Release fields the app may edit, with how each one is stored.
const RELEASE_FIELDS: &[(&str, FieldKind)] = &[
    ("title", FieldKind::RequiredText),
    ("version_title", FieldKind::Text),
    ("catalog_number", FieldKind::Text),
    (
        "release_type",
        FieldKind::Choice(&["single", "ep", "album", "compilation"]),
    ),
    ("release_date", FieldKind::Date),
    ("original_release_date", FieldKind::Date),
    ("genre", FieldKind::Text),
    ("subgenre", FieldKind::Text),
    ("parental_warning", FieldKind::Choice(PARENTAL_WARNINGS)),
    ("display_artist_name", FieldKind::Text),
    ("metadata_language", FieldKind::Language),
    ("p_line_year", FieldKind::Year),
    ("p_line_text", FieldKind::Text),
    ("c_line_year", FieldKind::Year),
    ("c_line_text", FieldKind::Text),
    ("deal_territories", FieldKind::Territories),
    ("deal_start_date", FieldKind::Date),
    ("deal_commercial_models", FieldKind::CommercialModels),
];

const RECORDING_FIELDS: &[(&str, FieldKind)] = &[
    ("title", FieldKind::RequiredText),
    ("version_title", FieldKind::Text),
    ("genre", FieldKind::Text),
    ("subgenre", FieldKind::Text),
    ("ai_use", FieldKind::Choice(&["none", "partly", "all"])),
    ("recording_type", FieldKind::Choice(RECORDING_TYPES)),
    ("parental_warning", FieldKind::Choice(PARENTAL_WARNINGS)),
    ("display_artist_name", FieldKind::Text),
    ("metadata_language", FieldKind::Language),
    ("duration_ms", FieldKind::Duration),
    ("p_line_year", FieldKind::Year),
    ("p_line_text", FieldKind::Text),
    ("c_line_year", FieldKind::Year),
    ("c_line_text", FieldKind::Text),
];

pub const PARENTAL_WARNINGS: &[&str] = &[
    "NotExplicit",
    "Explicit",
    "ExplicitContentEdited",
    "NoAdviceAvailable",
];
pub const RECORDING_TYPES: &[&str] = &[
    "MusicalWorkSoundRecording",
    "NonMusicalWorkSoundRecording",
    "SpokenWordSoundRecording",
];
pub const CREDIT_ROLES: &[&str] = &[
    "main",
    "featured",
    "remixer",
    "producer",
    "composer",
    "mixer",
    "mastering",
];
/// ISO 3166-1 alpha-2 codes currently assigned (249), the countries DDEX's AVS
/// CurrentTerritoryCode list takes. User-assigned codes such as ZZ are not among them.
pub const TERRITORY_CODES: &[&str] = &[
    "AD", "AE", "AF", "AG", "AI", "AL", "AM", "AO", "AQ", "AR", "AS", "AT", "AU", "AW", "AX", "AZ",
    "BA", "BB", "BD", "BE", "BF", "BG", "BH", "BI", "BJ", "BL", "BM", "BN", "BO", "BQ", "BR", "BS",
    "BT", "BV", "BW", "BY", "BZ", "CA", "CC", "CD", "CF", "CG", "CH", "CI", "CK", "CL", "CM", "CN",
    "CO", "CR", "CU", "CV", "CW", "CX", "CY", "CZ", "DE", "DJ", "DK", "DM", "DO", "DZ", "EC", "EE",
    "EG", "EH", "ER", "ES", "ET", "FI", "FJ", "FK", "FM", "FO", "FR", "GA", "GB", "GD", "GE", "GF",
    "GG", "GH", "GI", "GL", "GM", "GN", "GP", "GQ", "GR", "GS", "GT", "GU", "GW", "GY", "HK", "HM",
    "HN", "HR", "HT", "HU", "ID", "IE", "IL", "IM", "IN", "IO", "IQ", "IR", "IS", "IT", "JE", "JM",
    "JO", "JP", "KE", "KG", "KH", "KI", "KM", "KN", "KP", "KR", "KW", "KY", "KZ", "LA", "LB", "LC",
    "LI", "LK", "LR", "LS", "LT", "LU", "LV", "LY", "MA", "MC", "MD", "ME", "MF", "MG", "MH", "MK",
    "ML", "MM", "MN", "MO", "MP", "MQ", "MR", "MS", "MT", "MU", "MV", "MW", "MX", "MY", "MZ", "NA",
    "NC", "NE", "NF", "NG", "NI", "NL", "NO", "NP", "NR", "NU", "NZ", "OM", "PA", "PE", "PF", "PG",
    "PH", "PK", "PL", "PM", "PN", "PR", "PS", "PT", "PW", "PY", "QA", "RE", "RO", "RS", "RU", "RW",
    "SA", "SB", "SC", "SD", "SE", "SG", "SH", "SI", "SJ", "SK", "SL", "SM", "SN", "SO", "SR", "SS",
    "ST", "SV", "SX", "SY", "SZ", "TC", "TD", "TF", "TG", "TH", "TJ", "TK", "TL", "TM", "TN", "TO",
    "TR", "TT", "TV", "TW", "TZ", "UA", "UG", "UM", "US", "UY", "UZ", "VA", "VC", "VE", "VG", "VI",
    "VN", "VU", "WF", "WS", "YE", "YT", "ZA", "ZM", "ZW",
];
/// How a release may be offered, in the order they are stored.
pub const COMMERCIAL_MODELS: &[&str] = &["streaming", "download"];

#[derive(Debug, Clone, Copy)]
enum FieldKind {
    RequiredText,
    Text,
    Choice(&'static [&'static str]),
    Date,
    Year,
    Language,
    /// Typed as "m:ss" or "h:mm:ss", stored as milliseconds.
    Duration,
    /// `Worldwide`, or ISO 3166 two-letter country codes; stored space-separated.
    Territories,
    /// Some of `COMMERCIAL_MODELS`; stored space-separated in that order.
    CommercialModels,
}

enum Value {
    Text(Option<String>),
    Int(Option<i64>),
}

fn parse_field(name: &str, kind: FieldKind, raw: Option<&str>) -> Result<Value> {
    let raw = raw.map(str::trim).filter(|s| !s.is_empty());
    let invalid = |why: &str| Error::Invalid(format!("{}: {why}", name.replace('_', " ")));
    Ok(match kind {
        FieldKind::RequiredText => Value::Text(Some(
            raw.ok_or_else(|| invalid("cannot be empty"))?.to_string(),
        )),
        FieldKind::Text => Value::Text(raw.map(str::to_string)),
        FieldKind::Choice(options) => match raw {
            None => Value::Text(None),
            Some(v) if options.contains(&v) => Value::Text(Some(v.into())),
            Some(_) => return Err(invalid(&format!("choose one of {}", options.join(", ")))),
        },
        FieldKind::Date => match raw {
            None => Value::Text(None),
            Some(v) => {
                valid_date(v).ok_or_else(|| invalid("use a full date, DD-MM-YYYY"))?;
                Value::Text(Some(v.into()))
            }
        },
        FieldKind::Year => match raw {
            None => Value::Int(None),
            Some(v) => match v.parse::<i64>() {
                Ok(y) if (1900..=2100).contains(&y) => Value::Int(Some(y)),
                _ => return Err(invalid("use a four-digit year")),
            },
        },
        FieldKind::Language => match raw {
            None => Value::Text(None),
            Some(v) if crate::ern_export::is_language_code(v) => Value::Text(Some(v.into())),
            Some(_) => return Err(invalid("use a language code such as en or nl")),
        },
        FieldKind::Duration => match raw {
            None => Value::Int(None),
            Some(v) => Value::Int(Some(
                parse_clock(v).ok_or_else(|| invalid("use minutes and seconds, such as 6:16"))?,
            )),
        },
        FieldKind::Territories => match raw {
            None => Value::Text(None),
            Some(v) => Value::Text(Some(parse_territories(v).ok_or_else(|| {
                invalid("use Worldwide, or two-letter country codes such as NL BE DE")
            })?)),
        },
        FieldKind::CommercialModels => match raw {
            None => Value::Text(None),
            Some(v) => Value::Text(Some(
                parse_commercial_models(v)
                    .ok_or_else(|| invalid("choose streaming, download, or both"))?,
            )),
        },
    })
}

fn tokens(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
}

/// `Worldwide` on its own, or distinct assigned country codes, upper-cased, in the order typed.
pub fn parse_territories(raw: &str) -> Option<String> {
    let mut codes: Vec<String> = Vec::new();
    for t in tokens(raw) {
        if t.eq_ignore_ascii_case("worldwide") {
            codes.push("Worldwide".into());
        } else {
            // Only assigned ISO 3166-1 codes: ZZ has the shape but is not a country.
            let code = t.to_ascii_uppercase();
            TERRITORY_CODES.binary_search(&code.as_str()).ok()?;
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
    }
    let worldwide = codes.iter().any(|c| c == "Worldwide");
    if codes.is_empty() || (worldwide && codes.len() > 1) {
        return None;
    }
    Some(codes.join(" "))
}

/// Some of `COMMERCIAL_MODELS`, each once, in their fixed order.
pub fn parse_commercial_models(raw: &str) -> Option<String> {
    let typed: Vec<String> = tokens(raw).map(str::to_ascii_lowercase).collect();
    if typed.is_empty()
        || typed
            .iter()
            .any(|t| !COMMERCIAL_MODELS.contains(&t.as_str()))
    {
        return None;
    }
    Some(
        COMMERCIAL_MODELS
            .iter()
            .filter(|m| typed.iter().any(|t| t == *m))
            .copied()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// "6:16" or "1:02:03" to milliseconds.
pub fn parse_clock(raw: &str) -> Option<i64> {
    let parts: Vec<&str> = raw.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut total: i64 = 0;
    for (i, p) in parts.iter().enumerate() {
        let n: i64 = p.parse().ok()?;
        if n < 0 || (i > 0 && n >= 60) {
            return None;
        }
        total = total * 60 + n;
    }
    (total > 0).then_some(total * 1000)
}

pub fn valid_date(raw: &str) -> Option<time::Date> {
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    if raw.len() != 10 {
        return None;
    }
    time::Date::parse(raw, fmt).ok()
}

pub fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

pub struct Catalogue {
    conn: Connection,
    author: String,
}

impl Catalogue {
    /// Open (or create) the catalogue file. `author` names who makes the edits in this session.
    pub fn open(path: &Path, author: &str) -> Result<Self> {
        Self::setup(Connection::open(path)?, author)
    }

    pub fn open_in_memory(author: &str) -> Result<Self> {
        Self::setup(Connection::open_in_memory()?, author)
    }

    fn setup(conn: Connection, author: &str) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        // Each step takes the write lock before it reads the version, so two processes opening
        // the same catalogue during an upgrade run every step exactly once.
        for (i, step) in MIGRATIONS.iter().enumerate() {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let done = (|| -> Result<()> {
                let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
                if version.max(0) as usize <= i {
                    conn.execute_batch(step)?;
                    conn.pragma_update(None, "user_version", (i + 1) as i64)?;
                }
                Ok(())
            })();
            match done {
                Ok(()) => conn.execute_batch("COMMIT")?,
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e);
                }
            }
        }
        Ok(Self {
            conn,
            author: author.to_string(),
        })
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn log(
        &self,
        table: &str,
        row_id: &str,
        op: &str,
        detail: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO changes (at, author, table_name, row_id, op, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now(), self.author, table, row_id, op, detail],
        )?;
        Ok(())
    }

    /// Number of logged changes; the sync layer reads from here.
    pub fn change_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM changes", [], |r| r.get(0))?)
    }

    // ---- labels and parties ----

    pub fn labels(&self) -> Result<Vec<Label>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, ddex_party_id FROM labels ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(Label {
                id: r.get(0)?,
                name: r.get(1)?,
                ddex_party_id: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn label(&self, id: &str) -> Result<Label> {
        self.conn
            .query_row(
                "SELECT id, name, ddex_party_id FROM labels WHERE id = ?1",
                [id],
                |r| {
                    Ok(Label {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        ddex_party_id: r.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("label".into()))
    }

    /// The label with this name, created if it does not exist yet.
    pub fn ensure_label(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("label name cannot be empty".into()));
        }
        if let Some(id) = self
            .conn
            .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?
        {
            return Ok(id);
        }
        let id = new_id();
        self.conn.execute(
            "INSERT INTO labels (id, name, updated_at, author) VALUES (?1, ?2, ?3, ?4)",
            params![id, name, now(), self.author],
        )?;
        self.log("labels", &id, "insert", Some(name))?;
        Ok(id)
    }

    pub fn set_label_dpid(&self, id: &str, dpid: Option<&str>) -> Result<()> {
        let dpid = dpid.map(str::trim).filter(|s| !s.is_empty());
        if let Some(d) = dpid
            && !crate::ern_export::is_dpid(d)
        {
            return Err(Error::Invalid(
                "a DDEX party ID starts with PADPIDA, then letters and digits".into(),
            ));
        }
        let n = self.conn.execute(
            "UPDATE labels SET ddex_party_id = ?2, updated_at = ?3, author = ?4 WHERE id = ?1",
            params![id, dpid, now(), self.author],
        )?;
        if n == 0 {
            return Err(Error::NotFound("label".into()));
        }
        self.log("labels", id, "update", Some("ddex_party_id"))
    }

    /// The party with this name (matched ignoring case and spacing), created if new.
    pub fn ensure_party(&self, name: &str) -> Result<String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err(Error::Invalid("artist name cannot be empty".into()));
        }
        let key = crate::ids::party_match_key(&name);
        if let Some(id) = self
            .conn
            .query_row("SELECT id FROM parties WHERE match_key = ?1", [&key], |r| {
                r.get(0)
            })
            .optional()?
        {
            return Ok(id);
        }
        let id = new_id();
        self.conn.execute(
            "INSERT INTO parties (id, display_name, match_key, updated_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, key, now(), self.author],
        )?;
        self.log("parties", &id, "insert", Some(&name))?;
        Ok(id)
    }

    pub fn parties(&self) -> Result<Vec<Party>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, display_name FROM parties ORDER BY match_key")?;
        let rows = stmt.query_map([], |r| {
            Ok(Party {
                id: r.get(0)?,
                display_name: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- releases ----

    pub fn release(&self, id: &str) -> Result<Release> {
        self.conn
            .query_row(
                &format!("SELECT {RELEASE_COLUMNS} FROM releases WHERE id = ?1"),
                [id],
                release_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("release".into()))
    }

    pub fn release_by_upc(&self, upc: &str) -> Result<Option<Release>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RELEASE_COLUMNS} FROM releases WHERE upc = ?1"),
                [upc],
                release_row,
            )
            .optional()?)
    }

    /// Releases matching `query` (title, artist, UPC or catalogue number), newest first.
    pub fn releases(&self, query: &str) -> Result<Vec<ReleaseSummary>> {
        let like = format!("%{}%", query.trim().to_lowercase());
        let mut stmt = self.conn.prepare(
            "SELECT r.id, r.upc, r.title, r.display_artist_name, l.name, r.release_type,
                    r.release_date, r.catalog_number,
                    (SELECT count(*) FROM release_tracks t WHERE t.release_id = r.id)
             FROM releases r JOIN labels l ON l.id = r.label_id
             WHERE ?1 = '%%' OR lower(r.title) LIKE ?1 OR lower(coalesce(r.display_artist_name, '')) LIKE ?1
                OR r.upc LIKE ?1 OR lower(coalesce(r.catalog_number, '')) LIKE ?1
             ORDER BY coalesce(r.release_date, '9999') DESC, r.title",
        )?;
        let rows = stmt
            .query_map([like], |r| {
                Ok(ReleaseSummary {
                    id: r.get(0)?,
                    upc: r.get(1)?,
                    title: r.get(2)?,
                    display_artist_name: r.get(3)?,
                    label: r.get(4)?,
                    release_type: r.get(5)?,
                    release_date: r.get(6)?,
                    catalog_number: r.get(7)?,
                    tracks: r.get(8)?,
                    missing: 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|mut s| {
                s.missing = crate::readiness::check(self, &s.id)?.len() as i64;
                Ok(s)
            })
            .collect()
    }

    pub fn create_release(
        &self,
        label_id: &str,
        upc: &str,
        title: &str,
        release_type: &str,
    ) -> Result<String> {
        let upc = crate::ids::canonical_gtin(upc).ok_or_else(|| {
            Error::Invalid("UPC/EAN: enter 12 or 13 digits with a valid check digit".into())
        })?;
        if self.release_by_upc(&upc)?.is_some() {
            return Err(Error::Invalid(format!(
                "a release with UPC {upc} already exists"
            )));
        }
        let title = title.trim();
        if title.is_empty() {
            return Err(Error::Invalid("title cannot be empty".into()));
        }
        if !["single", "ep", "album", "compilation"].contains(&release_type) {
            return Err(Error::Invalid(
                "release type: single, ep, album or compilation".into(),
            ));
        }
        self.label(label_id)?;
        let id = new_id();
        self.conn.execute(
            "INSERT INTO releases (id, label_id, upc, title, release_type, updated_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, label_id, upc, title, release_type, now(), self.author],
        )?;
        self.log("releases", &id, "insert", Some(&upc))?;
        Ok(id)
    }

    fn ensure_unlocked(&self, release_id: &str) -> Result<()> {
        if self.release(release_id)?.locked_at.is_some() {
            return Err(Error::Locked);
        }
        Ok(())
    }

    /// Releases that hold this recording and are locked.
    fn recording_locked(&self, recording_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM release_tracks t JOIN releases r ON r.id = t.release_id
              WHERE t.recording_id = ?1 AND r.locked_at IS NOT NULL)",
            [recording_id],
            |r| r.get(0),
        )?)
    }

    /// Set one editable field of a release. Empty text clears an optional field.
    pub fn update_release(&self, id: &str, field: &str, value: Option<&str>) -> Result<Release> {
        let kind = RELEASE_FIELDS
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, k)| *k)
            .ok_or_else(|| Error::Invalid(format!("{field} cannot be edited")))?;
        self.ensure_unlocked(id)?;
        self.set_field("releases", id, field, parse_field(field, kind, value)?)?;
        self.release(id)
    }

    pub fn recording(&self, id: &str) -> Result<Recording> {
        self.conn
            .query_row(
                &format!("SELECT {RECORDING_COLUMNS} FROM recordings WHERE id = ?1"),
                [id],
                recording_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("recording".into()))
    }

    pub fn recording_by_isrc(&self, isrc: &str) -> Result<Option<Recording>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RECORDING_COLUMNS} FROM recordings WHERE isrc = ?1"),
                [isrc],
                recording_row,
            )
            .optional()?)
    }

    pub fn update_recording(
        &self,
        id: &str,
        field: &str,
        value: Option<&str>,
    ) -> Result<Recording> {
        let kind = RECORDING_FIELDS
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, k)| *k)
            .ok_or_else(|| Error::Invalid(format!("{field} cannot be edited")))?;
        self.recording(id)?;
        if self.recording_locked(id)? {
            return Err(Error::Locked);
        }
        self.set_field("recordings", id, field, parse_field(field, kind, value)?)?;
        self.recording(id)
    }

    fn set_field(&self, table: &str, id: &str, field: &str, value: Value) -> Result<()> {
        // `table` and `field` come from the constant lists above, never from input.
        let sql =
            format!("UPDATE {table} SET {field} = ?2, updated_at = ?3, author = ?4 WHERE id = ?1");
        let n = match value {
            Value::Text(v) => self
                .conn
                .execute(&sql, params![id, v, now(), self.author])?,
            Value::Int(v) => self
                .conn
                .execute(&sql, params![id, v, now(), self.author])?,
        };
        if n == 0 {
            return Err(Error::NotFound(table.trim_end_matches('s').into()));
        }
        self.log(table, id, "update", Some(field))
    }

    /// Add a new recording as the next track of a release.
    pub fn add_track(
        &self,
        release_id: &str,
        isrc: &str,
        title: &str,
        disc: i64,
    ) -> Result<String> {
        self.ensure_unlocked(release_id)?;
        let isrc = crate::ids::normalize_isrc(isrc);
        if !crate::ids::is_valid_isrc(&isrc) {
            return Err(Error::Invalid(
                "ISRC: two letters, three letters or digits, then seven digits".into(),
            ));
        }
        let recording_id = match self.recording_by_isrc(&isrc)? {
            Some(r) => r.id,
            None => {
                let title = title.trim();
                if title.is_empty() {
                    return Err(Error::Invalid("title cannot be empty".into()));
                }
                let id = new_id();
                self.conn.execute(
                    "INSERT INTO recordings (id, isrc, title, updated_at, author) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, isrc, title, now(), self.author],
                )?;
                self.log("recordings", &id, "insert", Some(&isrc))?;
                id
            }
        };
        if disc < 1 {
            return Err(Error::Invalid("disc numbers start at 1".into()));
        }
        let next: i64 = self.conn.query_row(
            "SELECT coalesce(max(position), 0) + 1 FROM release_tracks WHERE release_id = ?1 AND disc = ?2",
            params![release_id, disc],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO release_tracks (release_id, recording_id, disc, position) VALUES (?1, ?2, ?3, ?4)",
            params![release_id, recording_id, disc, next],
        )?;
        self.log(
            "release_tracks",
            release_id,
            "insert",
            Some(&format!("{disc}:{next}")),
        )?;
        Ok(recording_id)
    }

    /// Move a track up or down by one place on its disc.
    pub fn move_track(&self, release_id: &str, disc: i64, position: i64, delta: i64) -> Result<()> {
        self.ensure_unlocked(release_id)?;
        let target = position + delta;
        let exists = |p: i64| -> Result<bool> {
            Ok(self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM release_tracks WHERE release_id = ?1 AND disc = ?2 AND position = ?3)",
                params![release_id, disc, p],
                |r| r.get(0),
            )?)
        };
        if delta.abs() != 1 || !exists(position)? || !exists(target)? {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE release_tracks SET position = ?4 WHERE release_id = ?1 AND disc = ?2 AND position = ?3",
            params![release_id, disc, position, PARKED],
        )?;
        tx.execute(
            "UPDATE release_tracks SET position = ?4 WHERE release_id = ?1 AND disc = ?2 AND position = ?3",
            params![release_id, disc, target, position],
        )?;
        tx.execute(
            "UPDATE release_tracks SET position = ?3 WHERE release_id = ?1 AND disc = ?2 AND position = ?4",
            params![release_id, disc, target, PARKED],
        )?;
        tx.commit()?;
        self.log(
            "release_tracks",
            release_id,
            "update",
            Some(&format!("{disc}:{position}->{target}")),
        )
    }

    /// Take a track off a release; the recording stays in the catalogue.
    pub fn remove_track(&self, release_id: &str, disc: i64, position: i64) -> Result<()> {
        self.ensure_unlocked(release_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            "DELETE FROM release_tracks WHERE release_id = ?1 AND disc = ?2 AND position = ?3",
            params![release_id, disc, position],
        )?;
        if n == 0 {
            return Err(Error::NotFound("track".into()));
        }
        // Close the gap: positions stay 1..n.
        let mut stmt = tx.prepare(
            "SELECT position FROM release_tracks WHERE release_id = ?1 AND disc = ?2 AND position > ?3 ORDER BY position",
        )?;
        let later: Vec<i64> = stmt
            .query_map(params![release_id, disc, position], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        for p in later {
            tx.execute(
                "UPDATE release_tracks SET position = ?4 WHERE release_id = ?1 AND disc = ?2 AND position = ?3",
                params![release_id, disc, p, p - 1],
            )?;
        }
        tx.commit()?;
        self.log(
            "release_tracks",
            release_id,
            "delete",
            Some(&format!("{disc}:{position}")),
        )
    }

    pub fn tracks(&self, release_id: &str) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare(
            "SELECT release_id, recording_id, disc, position FROM release_tracks
             WHERE release_id = ?1 ORDER BY disc, position",
        )?;
        let rows = stmt.query_map([release_id], |r| {
            Ok(Track {
                release_id: r.get(0)?,
                recording_id: r.get(1)?,
                disc: r.get(2)?,
                position: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- credits ----

    /// Credit `name` with `role` on a release (artists only) or a recording.
    /// Credits typed in the app are approved: the user is the label.
    pub fn add_credit(
        &self,
        owner: Owner<'_>,
        name: &str,
        role: &str,
        approved: bool,
    ) -> Result<String> {
        if !CREDIT_ROLES.contains(&role) {
            return Err(Error::Invalid(format!(
                "role: one of {}",
                CREDIT_ROLES.join(", ")
            )));
        }
        let (recording_id, release_id) = match owner {
            Owner::Release(id) => {
                self.ensure_unlocked(id)?;
                if !matches!(role, "main" | "featured") {
                    return Err(Error::Invalid(
                        "a release credits its main and featured artists only".into(),
                    ));
                }
                (None, Some(id))
            }
            Owner::Recording(id) => {
                if self.recording_locked(id)? {
                    return Err(Error::Locked);
                }
                (Some(id), None)
            }
        };
        let party_id = self.ensure_party(name)?;
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM credits WHERE party_id = ?1 AND role = ?2
                 AND recording_id IS ?3 AND release_id IS ?4",
                params![party_id, role, recording_id, release_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let position: i64 = self.conn.query_row(
            "SELECT coalesce(max(position) + 1, 0) FROM credits WHERE recording_id IS ?1 AND release_id IS ?2",
            params![recording_id, release_id],
            |r| r.get(0),
        )?;
        let id = new_id();
        self.conn.execute(
            "INSERT INTO credits (id, recording_id, release_id, party_id, role, position, approved, updated_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, recording_id, release_id, party_id, role, position, approved, now(), self.author],
        )?;
        self.log("credits", &id, "insert", Some(role))?;
        Ok(id)
    }

    pub fn remove_credit(&self, id: &str) -> Result<()> {
        let (recording_id, release_id): (Option<String>, Option<String>) = self
            .conn
            .query_row(
                "SELECT recording_id, release_id FROM credits WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("credit".into()))?;
        if let Some(r) = release_id {
            self.ensure_unlocked(&r)?;
        }
        if let Some(r) = recording_id
            && self.recording_locked(&r)?
        {
            return Err(Error::Locked);
        }
        self.conn
            .execute("DELETE FROM credits WHERE id = ?1", [id])?;
        self.log("credits", id, "delete", None)
    }

    pub fn credits(&self, owner: Owner<'_>) -> Result<Vec<CreditRow>> {
        let (col, id) = match owner {
            Owner::Release(id) => ("release_id", id),
            Owner::Recording(id) => ("recording_id", id),
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT c.id, c.party_id, p.display_name, c.role, c.position, c.approved
             FROM credits c JOIN parties p ON p.id = c.party_id
             WHERE c.{col} = ?1 ORDER BY c.position, c.id"
        ))?;
        let rows = stmt.query_map([id], |r| {
            Ok(CreditRow {
                id: r.get(0)?,
                party_id: r.get(1)?,
                name: r.get(2)?,
                role: r.get(3)?,
                position: r.get(4)?,
                approved: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- assets ----

    /// Check a file and attach it as a recording's master or a release's artwork, replacing any
    /// file attached before. The file stays where it is; LabelKit keeps its path and hash.
    pub fn attach(&self, owner: Owner<'_>, kind: &str, path: &Path) -> Result<Asset> {
        let (owner_kind, owner_id) = match (owner, kind) {
            (Owner::Recording(id), "master") => {
                if self.recording_locked(id)? {
                    return Err(Error::Locked);
                }
                self.recording(id)?;
                ("recording", id)
            }
            (Owner::Release(id), "artwork") => {
                self.ensure_unlocked(id)?;
                ("release", id)
            }
            _ => {
                return Err(Error::Invalid(
                    "masters go on recordings, artwork on releases".into(),
                ));
            }
        };
        let (sha256, bytes) = crate::checks::hash_file(path)?;
        let mut report = if kind == "master" {
            crate::checks::check_master(path)
        } else {
            crate::checks::check_artwork(path)
        };
        if kind == "master"
            && let (Some(measured), Some(declared)) =
                (report.duration_ms, self.recording(owner_id)?.duration_ms)
            && (measured - declared).abs() > 1000
        {
            report.findings.push(crate::checks::CheckFinding {
                level: crate::checks::Level::Warning,
                code: "master.duration".into(),
                message: format!(
                    "The master runs {}, the catalogue says {}.",
                    crate::ids::format_duration(Some(measured)),
                    crate::ids::format_duration(Some(declared))
                ),
            });
        }
        let id = new_id();
        let path_text = path.to_string_lossy().to_string();
        let report_json = serde_json::to_string(&report)?;
        let at = now();
        let width = report.width.map(i64::from);
        let height = report.height.map(i64::from);
        let format = report.format.clone();
        self.conn.execute(
            "INSERT INTO assets (id, owner_kind, owner_id, kind, path, sha256, bytes, report, width, height, format, checked_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (owner_kind, owner_id, kind) DO UPDATE SET
               id = excluded.id, path = excluded.path, sha256 = excluded.sha256, bytes = excluded.bytes,
               report = excluded.report, width = excluded.width, height = excluded.height,
               format = excluded.format, checked_at = excluded.checked_at, author = excluded.author",
            params![id, owner_kind, owner_id, kind, path_text, sha256, bytes, report_json, width, height, format, at, self.author],
        )?;
        self.log("assets", owner_id, "upsert", Some(kind))?;
        // A master fills in a missing duration; it never overwrites one the label typed.
        if kind == "master"
            && let Some(ms) = report.duration_ms
            && ms > 0
        {
            self.conn.execute(
                "UPDATE recordings SET duration_ms = ?2, updated_at = ?3, author = ?4
                 WHERE id = ?1 AND duration_ms IS NULL",
                params![owner_id, ms, at, self.author],
            )?;
        }
        Ok(Asset {
            id,
            owner_kind: owner_kind.into(),
            owner_id: owner_id.into(),
            kind: kind.into(),
            path: path_text,
            sha256,
            bytes,
            report,
            width,
            height,
            format,
            checked_at: at,
        })
    }

    pub fn asset(&self, owner: Owner<'_>, kind: &str) -> Result<Option<Asset>> {
        let (owner_kind, owner_id) = match owner {
            Owner::Release(id) => ("release", id),
            Owner::Recording(id) => ("recording", id),
        };
        Ok(self
            .conn
            .query_row(
                "SELECT id, owner_kind, owner_id, kind, path, sha256, bytes, report, checked_at,
                        width, height, format
                 FROM assets WHERE owner_kind = ?1 AND owner_id = ?2 AND kind = ?3",
                params![owner_kind, owner_id, kind],
                |r| {
                    let report: String = r.get(7)?;
                    Ok(Asset {
                        id: r.get(0)?,
                        owner_kind: r.get(1)?,
                        owner_id: r.get(2)?,
                        kind: r.get(3)?,
                        path: r.get(4)?,
                        sha256: r.get(5)?,
                        bytes: r.get(6)?,
                        report: serde_json::from_str::<CheckReport>(&report).unwrap_or_default(),
                        checked_at: r.get(8)?,
                        width: r.get(9)?,
                        height: r.get(10)?,
                        format: r.get(11)?,
                    })
                },
            )
            .optional()?)
    }

    /// Everything the release view shows.
    pub fn release_detail(&self, id: &str) -> Result<ReleaseDetail> {
        let release = self.release(id)?;
        let label = self.label(&release.label_id)?;
        let credits = self.credits(Owner::Release(id))?;
        let mut tracks = Vec::new();
        let mut assets = Vec::new();
        if let Some(a) = self.asset(Owner::Release(id), "artwork")? {
            assets.push(a);
        }
        for t in self.tracks(id)? {
            let recording = self.recording(&t.recording_id)?;
            let artists = self.credits(Owner::Recording(&t.recording_id))?;
            if let Some(a) = self.asset(Owner::Recording(&t.recording_id), "master")? {
                assets.push(a);
            }
            tracks.push(TrackRow {
                disc: t.disc,
                position: t.position,
                recording,
                artists,
            });
        }
        let readiness = crate::readiness::check(self, id)?;
        Ok(ReleaseDetail {
            release,
            label,
            credits,
            tracks,
            assets,
            readiness,
        })
    }
}

/// What a credit or a file hangs on.
#[derive(Debug, Clone, Copy)]
pub enum Owner<'a> {
    Release(&'a str),
    Recording(&'a str),
}

const RELEASE_COLUMNS: &str =
    "id, label_id, upc, catalog_number, title, version_title, release_type,
    release_date, original_release_date, genre, subgenre, parental_warning, display_artist_name,
    metadata_language, p_line_year, p_line_text, c_line_year, c_line_text, locked_at, updated_at,
    deal_territories, deal_start_date, deal_commercial_models";

fn release_row(r: &Row<'_>) -> rusqlite::Result<Release> {
    Ok(Release {
        id: r.get(0)?,
        label_id: r.get(1)?,
        upc: r.get(2)?,
        catalog_number: r.get(3)?,
        title: r.get(4)?,
        version_title: r.get(5)?,
        release_type: r.get(6)?,
        release_date: r.get(7)?,
        original_release_date: r.get(8)?,
        genre: r.get(9)?,
        subgenre: r.get(10)?,
        parental_warning: r.get(11)?,
        display_artist_name: r.get(12)?,
        metadata_language: r.get(13)?,
        p_line_year: r.get(14)?,
        p_line_text: r.get(15)?,
        c_line_year: r.get(16)?,
        c_line_text: r.get(17)?,
        locked_at: r.get(18)?,
        updated_at: r.get(19)?,
        deal_territories: r.get(20)?,
        deal_start_date: r.get(21)?,
        deal_commercial_models: r.get(22)?,
    })
}

const RECORDING_COLUMNS: &str =
    "id, isrc, title, version_title, duration_ms, genre, subgenre, ai_use,
    recording_type, parental_warning, display_artist_name, metadata_language, updated_at,
    p_line_year, p_line_text, c_line_year, c_line_text";

fn recording_row(r: &Row<'_>) -> rusqlite::Result<Recording> {
    Ok(Recording {
        id: r.get(0)?,
        isrc: r.get(1)?,
        title: r.get(2)?,
        version_title: r.get(3)?,
        duration_ms: r.get(4)?,
        genre: r.get(5)?,
        subgenre: r.get(6)?,
        ai_use: r.get(7)?,
        recording_type: r.get(8)?,
        parental_warning: r.get(9)?,
        display_artist_name: r.get(10)?,
        metadata_language: r.get(11)?,
        updated_at: r.get(12)?,
        p_line_year: r.get(13)?,
        p_line_text: r.get(14)?,
        c_line_year: r.get(15)?,
        c_line_text: r.get(16)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Catalogue {
        Catalogue::open_in_memory("test").unwrap()
    }

    #[test]
    fn edits_are_validated_logged_and_blocked_once_locked() {
        let c = cat();
        let label = c.ensure_label("Epsilon Records").unwrap();
        assert_eq!(c.ensure_label("Epsilon Records").unwrap(), label);
        let id = c
            .create_release(&label, "0036000291452", "Night Drive", "ep")
            .unwrap();
        assert_eq!(c.release(&id).unwrap().upc, "036000291452");
        assert!(
            c.create_release(&label, "036000291452", "Again", "ep")
                .is_err()
        );
        assert!(
            c.create_release(&label, "036000291453", "Bad", "ep")
                .is_err()
        );

        let r = c
            .update_release(&id, "release_date", Some("2027-01-15"))
            .unwrap();
        assert_eq!(r.release_date.as_deref(), Some("2027-01-15"));
        assert!(
            c.update_release(&id, "release_date", Some("2027-02-30"))
                .is_err()
        );
        assert!(c.update_release(&id, "title", Some("  ")).is_err());
        assert!(c.update_release(&id, "upc", Some("1")).is_err());
        assert!(c.update_release(&id, "p_line_year", Some("26")).is_err());
        let r = c.update_release(&id, "genre", Some("")).unwrap();
        assert_eq!(r.genre, None);

        let rec = c
            .add_track(&id, "nl-a1b-26-00001", "Night Drive", 1)
            .unwrap();
        c.add_track(&id, "NLA1B2600002", "Night Drive (Dub)", 1)
            .unwrap();
        assert!(c.add_track(&id, "bad", "x", 1).is_err());
        c.move_track(&id, 1, 1, 1).unwrap();
        assert_eq!(c.tracks(&id).unwrap()[1].recording_id, rec);
        c.remove_track(&id, 1, 1).unwrap();
        let t = c.tracks(&id).unwrap();
        assert_eq!(
            (t.len(), t[0].position, t[0].recording_id.as_str()),
            (1, 1, rec.as_str())
        );

        let r = c
            .update_recording(&rec, "duration_ms", Some("6:16"))
            .unwrap();
        assert_eq!(r.duration_ms, Some(376_000));
        assert!(c.update_recording(&rec, "ai_use", Some("maybe")).is_err());

        c.add_credit(Owner::Release(&id), "Rook  Sable", "main", true)
            .unwrap();
        c.add_credit(Owner::Recording(&rec), "rook sable", "main", true)
            .unwrap();
        assert_eq!(c.parties().unwrap().len(), 1);
        assert!(
            c.add_credit(Owner::Release(&id), "X", "producer", true)
                .is_err()
        );

        assert!(c.change_count().unwrap() > 8);

        c.conn()
            .execute(
                "UPDATE releases SET locked_at = ?2 WHERE id = ?1",
                params![id, now()],
            )
            .unwrap();
        assert!(matches!(
            c.update_release(&id, "title", Some("x")),
            Err(Error::Locked)
        ));
        assert!(matches!(
            c.update_recording(&rec, "title", Some("x")),
            Err(Error::Locked)
        ));
        assert!(matches!(
            c.add_track(&id, "NLA1B2600003", "x", 1),
            Err(Error::Locked)
        ));
    }

    #[test]
    fn territories_and_commercial_models() {
        assert_eq!(parse_territories("worldwide").as_deref(), Some("Worldwide"));
        assert!(TERRITORY_CODES.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(TERRITORY_CODES.len(), 249);
        assert_eq!(parse_territories("gb us").as_deref(), Some("GB US"));
        assert_eq!(
            parse_territories(" nl, BE de nl ").as_deref(),
            Some("NL BE DE")
        );
        for bad in [
            "",
            "Worldwide NL",
            "NLD",
            "N1",
            "Netherlands",
            "ZZ",
            "nl zz",
            "XX",
        ] {
            assert_eq!(parse_territories(bad), None, "{bad}");
        }
        assert_eq!(
            parse_commercial_models("Download, streaming download").as_deref(),
            Some("streaming download")
        );
        assert_eq!(
            parse_commercial_models("streaming").as_deref(),
            Some("streaming")
        );
        assert_eq!(parse_commercial_models("rental"), None);
        assert_eq!(parse_commercial_models(" , "), None);
    }

    #[test]
    fn draft_upgrade_keeps_existing_splits_and_grants_no_access() {
        let conn = Connection::open_in_memory().unwrap();
        for step in &MIGRATIONS[..4] {
            conn.execute_batch(step).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        let old = Catalogue {
            conn,
            author: "device".into(),
        };
        let label = old.ensure_label("Label").unwrap();
        let release = old
            .create_release(&label, "036000291452", "Title", "single")
            .unwrap();
        // Seed the shipped schema without invoking the current approval-aware writer.
        let payee = crate::royalties::ensure_payee(&old, "Payee").unwrap();
        old.conn.execute(
            "INSERT INTO royalty_splits (release_id,payee_id,share_ppm,contract_id,updated_at,author)
             VALUES (?, ?, 250000, 'prior', 'then', 'device')",
            params![release, payee],
        ).unwrap();
        old.conn.execute_batch("INSERT INTO royalty_periods VALUES ('period','2026-01-01','2026-01-31','then','device')").unwrap();
        old.conn.execute(
            "INSERT INTO statements VALUES ('existing','period',?,'EUR',0,0,125000,0,125000,'then','device')",
            [&payee],
        ).unwrap();
        old.conn.execute(
            "INSERT INTO ledger (id,payee_id,statement_id,kind,amount_micros,currency,on_date,at,author)
             VALUES ('entry',?,'existing','adjustment',125000,'EUR','2026-01-01','then','device')",
            [&payee],
        ).unwrap();
        let splits = crate::royalties::splits(&old, &release).unwrap();
        let upgraded = Catalogue::setup(old.conn, "device").unwrap();
        let reopened = Catalogue::setup(upgraded.conn, "device").unwrap();
        assert_eq!(
            crate::royalties::splits(&reopened, &release).unwrap(),
            splits
        );
        let prior = crate::royalties::statements(&reopened, Some(&payee)).unwrap();
        assert_eq!(prior.len(), 1);
        assert_eq!(prior[0].period_end, "2026-01-31");
        assert_eq!(prior[0].closing_micros, 125000);
        assert_eq!(prior[0].totals[4], "0,13 EUR");
        let pdf = crate::royalties::statement_pdf(&reopened, "existing").unwrap();
        let text = printpdf::PdfDocument::parse(&pdf, &Default::default(), &mut vec![])
            .unwrap()
            .extract_text()
            .concat()
            .join(" ");
        assert!(text.contains("0,13 EUR"), "{text}");
        // The pre-upgrade writer omits the policy marker. Its insert must
        // fail even with a distinct currency and a valid statement period.
        let error = reopened
            .conn
            .execute(
                "INSERT INTO statements (id,royalty_period_id,payee_id,currency,opening_micros,
              earned_micros,charged_micros,paid_micros,closing_micros,issued_at,author)
             VALUES ('stale','period',?,'USD',0,0,0,0,0,'now','old')",
                [&payee],
            )
            .unwrap_err();
        assert!(error.to_string().contains("Update LabelKit"));
        assert_eq!(
            crate::royalties::statements(&reopened, None).unwrap(),
            prior
        );
        assert!(
            crate::royalties::recoupment_releases(&reopened)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::royalties::balances(&reopened, &payee).unwrap()["EUR"],
            125000
        );
        assert!(
            reopened
                .conn
                .prepare("PRAGMA foreign_key_check")
                .unwrap()
                .query([])
                .unwrap()
                .next()
                .unwrap()
                .is_none()
        );
        assert!(crate::contracts::history(&reopened, "device", &label, &release).is_err());
    }

    #[test]
    fn upgrading_a_shipped_catalogue_keeps_its_rows_and_reads_cover_size() {
        // 1: the first build; 2: a build that added royalties.
        for shipped in [1, 2] {
            upgrade_from(shipped);
        }
    }

    fn upgrade_from(shipped: usize) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("catalogue.db");
        {
            let conn = Connection::open(&file).unwrap();
            for step in &MIGRATIONS[..shipped] {
                conn.execute_batch(step).unwrap();
            }
            conn.pragma_update(None, "user_version", shipped as i64)
                .unwrap();
            conn.execute_batch(
                r#"INSERT INTO labels (id, name, ddex_party_id, updated_at, author)
                   VALUES ('l1', 'Epsilon Records', 'PADPIDA0000000001A', 'x', 'a');
                   INSERT INTO releases (id, label_id, upc, title, release_type, p_line_year, p_line_text, updated_at, author)
                   VALUES ('r1', 'l1', '036000291452', 'Night Drive', 'ep', 2026, '2026 Epsilon Records', 'x', 'a');
                   INSERT INTO recordings (id, isrc, title, updated_at, author)
                   VALUES ('t1', 'NLA1B2600001', 'Night Drive', 'x', 'a');
                   INSERT INTO assets (id, owner_kind, owner_id, kind, path, sha256, bytes, report, checked_at, author)
                   VALUES ('a1', 'release', 'r1', 'artwork', '/covers/nd.png', 'ab', 10,
                           '{"findings":[],"format":"PNG","width":3000,"height":3000}', 'x', 'a');"#,
            )
            .unwrap();
        }
        let c = Catalogue::open(&file, "test").unwrap();
        let version: i64 = c
            .conn()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
        // The label's party ID, the release's lines and the recording stay as they were.
        assert_eq!(
            c.label("l1").unwrap().ddex_party_id.as_deref(),
            Some("PADPIDA0000000001A")
        );
        let r = c.release("r1").unwrap();
        assert_eq!(r.p_line_text.as_deref(), Some("2026 Epsilon Records"));
        assert_eq!(
            (
                r.deal_territories,
                r.deal_start_date,
                r.deal_commercial_models
            ),
            (None, None, None)
        );
        let rec = c.recording("t1").unwrap();
        assert_eq!((rec.p_line_year, rec.c_line_text), (None, None));
        let a = c.asset(Owner::Release("r1"), "artwork").unwrap().unwrap();
        assert_eq!(
            (a.width, a.height, a.format.as_deref(), a.sha256.as_str()),
            (Some(3000), Some(3000), Some("PNG"), "ab")
        );
        // Opening again runs nothing twice.
        drop(c);
        Catalogue::open(&file, "test").unwrap();
    }

    #[test]
    fn clock_and_dates() {
        assert_eq!(parse_clock("6:16"), Some(376_000));
        assert_eq!(parse_clock("1:02:03"), Some(3_723_000));
        assert_eq!(parse_clock("6:76"), None);
        assert_eq!(parse_clock("0:00"), None);
        assert!(valid_date("2024-02-29").is_some());
        assert!(valid_date("2023-02-29").is_none());
    }
}
