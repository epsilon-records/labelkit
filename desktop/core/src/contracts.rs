//! Release drafts, in-person signing and independent owner approval of royalty terms.
pub mod approval;
mod evidence;
pub mod sheets;
pub mod signing;
use crate::{Catalogue, Error, Result, db};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

pub(crate) const MIGRATION: &str = r#"
-- Local administrator grants only. No first-reader ownership.
CREATE TABLE contract_owners (
    label_id TEXT NOT NULL REFERENCES labels(id),
    user_id TEXT NOT NULL,
    PRIMARY KEY (label_id, user_id)
) STRICT;
CREATE UNIQUE INDEX releases_label_id_id ON releases(label_id, id);
CREATE TABLE contract_drafts (
    id TEXT PRIMARY KEY,
    label_id TEXT NOT NULL,
    release_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    rate_ppm INTEGER NOT NULL CHECK (rate_ppm BETWEEN 0 AND 1000000),
    advance_micros INTEGER NOT NULL CHECK (advance_micros >= 0),
    currency TEXT NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    term_months INTEGER NOT NULL CHECK (term_months > 0),
    territory TEXT NOT NULL,
    snapshot TEXT NOT NULL CHECK (json_valid(snapshot)),
    digest TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    FOREIGN KEY (label_id, release_id) REFERENCES releases(label_id, id),
    UNIQUE (label_id, release_id, version)
) STRICT;
CREATE TRIGGER contract_append BEFORE INSERT ON contract_drafts
WHEN NEW.version <> (SELECT COALESCE(MAX(version),0)+1 FROM contract_drafts
    WHERE label_id=NEW.label_id AND release_id=NEW.release_id)
    OR EXISTS (SELECT 1 FROM contract_drafts WHERE id=NEW.id)
BEGIN SELECT RAISE(ABORT,'Expected next draft version'); END;
CREATE TRIGGER contract_no_edit BEFORE UPDATE ON contract_drafts
BEGIN SELECT RAISE(ABORT,'Immutable draft'); END;
CREATE TRIGGER contract_no_delete BEFORE DELETE ON contract_drafts
BEGIN SELECT RAISE(ABORT,'Immutable draft'); END;
"#;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub template: String,
    pub rate: String,
    pub advance: String,
    pub currency: String,
    pub term_months: u32,
    pub territory: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Line {
    pub heading: u8,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub input: Input,
    pub lines: Vec<Line>,
    pub label: String,
    pub title: String,
    pub upc: String,
    pub artist: Option<String>,
    pub catalog_number: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub version: i64,
    pub snapshot: Snapshot,
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub struct Version {
    #[serde(skip)]
    id: String,
    pub signatures: Vec<signing::Signature>,
    pub preview: Preview,
    pub author: String,
    pub saved_at: String,
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.into())
}

fn fixed(raw: &str, places: usize) -> Option<i64> {
    let (whole, fraction) = match raw.split_once(['.', ',']) {
        Some((_, "")) => return None,
        Some(pair) => pair,
        None => (raw, ""),
    };
    if whole.is_empty()
        || fraction.len() > places
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    format!("{whole}{fraction:0<places$}").parse().ok()
}

fn amounts(input: &Input) -> Result<(i64, i64)> {
    let rate = fixed(&input.rate, 4)
        .filter(|v| *v <= 1_000_000)
        .ok_or_else(|| invalid("Enter 0–100 percent with up to four decimal places."))?;
    let advance = fixed(&input.advance, 6)
        .ok_or_else(|| invalid("Enter a non-negative advance with up to six decimal places."))?;
    Ok((rate, advance))
}

// Parse headings before substitution. All field values remain literal text.
fn render(source: &str, fields: &[(&str, &str)]) -> Result<Vec<Line>> {
    if source.trim().is_empty()
        || source.len() > 65536
        || source.contains(['<', '>', '[', ']', '\x60'])
        || source
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid(
            "Supply up to 64 KiB of plain Markdown without HTML, links, images or code.",
        ));
    }
    let mut remaining = 262144usize;
    let mut lines = Vec::new();
    for line in source.lines() {
        let (heading, mut rest) = ["### ", "## ", "# "]
            .iter()
            .find_map(|prefix| {
                line.strip_prefix(prefix)
                    .map(|s| ((prefix.len() - 1) as u8, s))
            })
            .unwrap_or((0, line));
        let mut text = String::new();
        let bad = || invalid("Check the template field names and double braces.");
        while let Some(pos) = rest.find(['{', '}']) {
            text.push_str(&rest[..pos]);
            let (key, tail) = rest[pos..]
                .strip_prefix("{{")
                .and_then(|s| s.split_once("}}"))
                .ok_or_else(bad)?;
            let (_, value) = fields
                .iter()
                .find(|(name, _)| *name == key)
                .ok_or_else(bad)?;
            if value.trim().is_empty() || value.contains(['\n', '\r']) {
                return Err(invalid(&format!("Supply a single-line value for {key}.")));
            }
            remaining = remaining
                .checked_sub(value.len())
                .ok_or_else(|| invalid("Preview too large."))?;
            text.push_str(value);
            rest = tail;
        }
        text.push_str(rest);
        lines.push(Line { heading, text });
    }
    Ok(lines)
}

fn authorize(c: &Catalogue, user: &str, label: &str, release: &str) -> Result<()> {
    let allowed: bool = c.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM contract_owners o JOIN releases r ON r.label_id=o.label_id
         WHERE o.user_id=?1 AND o.label_id=?2 AND r.id=?3)",
        params![user, label, release],
        |r| r.get(0),
    )?;
    if user.is_empty() || !allowed {
        return Err(invalid(
            "Only a provisioned owner of this label can open contract drafts.",
        ));
    }
    Ok(())
}

pub fn preview(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    input: Input,
) -> Result<Preview> {
    let _read = c.conn().unchecked_transaction()?;
    build(c, user, label, release, input)
}

fn build(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    mut input: Input,
) -> Result<Preview> {
    authorize(c, user, label, release)?;
    amounts(&input)?;
    if input.term_months == 0
        || input.currency.len() != 3
        || !input.currency.bytes().all(|b| b.is_ascii_uppercase())
    {
        return Err(invalid(
            "Enter a positive term in months and a three-letter uppercase currency.",
        ));
    }
    input.territory = db::parse_territories(&input.territory)
        .ok_or_else(|| invalid("Enter Worldwide or assigned country codes."))?;
    let r = c.release(release)?;
    let name = c.label(label)?.name;
    let lines = render(
        &input.template,
        &[
            ("label", &name),
            ("title", &r.title),
            ("upc", &r.upc),
            (
                "artist",
                r.display_artist_name.as_deref().unwrap_or_default(),
            ),
            (
                "catalog_number",
                r.catalog_number.as_deref().unwrap_or_default(),
            ),
            ("rate", &input.rate),
            ("advance", &input.advance),
            ("currency", &input.currency),
            ("term_months", &input.term_months.to_string()),
            ("territory", &input.territory),
        ],
    )?;
    let snapshot = Snapshot {
        input,
        lines,
        label: name,
        title: r.title,
        upc: r.upc,
        artist: r.display_artist_name,
        catalog_number: r.catalog_number,
    };
    let version: i64 = c.conn().query_row(
        "SELECT COALESCE(MAX(version),0)+1 FROM contract_drafts
         WHERE label_id=?1 AND release_id=?2",
        params![label, release],
        |r| r.get(0),
    )?;
    let bytes = serde_json::to_vec(&(user, label, release, version, &snapshot))?;
    let digest = hash(&bytes);
    Ok(Preview {
        version,
        snapshot,
        digest,
    })
}

fn hash(bytes: &[u8]) -> String {
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut digest, "{byte:02x}").expect("writing to a String cannot fail");
    }
    digest
}

pub fn save(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    input: Input,
    expected: &str,
) -> Result<Version> {
    let tx = c.conn().unchecked_transaction()?;
    let preview = build(c, user, label, release, input)?;
    if expected != preview.digest {
        return Err(invalid(
            "The draft or catalogue changed. Preview again before saving.",
        ));
    }
    let input = &preview.snapshot.input;
    let (rate, advance) = amounts(input)?;
    let saved_at = db::now();
    let id = db::new_id();
    tx.execute(
        "INSERT INTO contract_drafts
        (id,label_id,release_id,version,rate_ppm,advance_micros,currency,
         term_months,territory,snapshot,digest,updated_at,author)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            id,
            label,
            release,
            preview.version,
            rate,
            advance,
            input.currency,
            input.term_months,
            input.territory,
            serde_json::to_string(&preview.snapshot)?,
            preview.digest,
            saved_at,
            user
        ],
    )?;
    tx.execute(
        "INSERT INTO changes (at,author,table_name,row_id,op,detail)
         VALUES (?,?,'contract_drafts',?,'insert',?)",
        params![saved_at, user, id, preview.digest],
    )?;
    tx.commit()?;
    Ok(Version {
        id,
        signatures: vec![],
        preview,
        author: user.into(),
        saved_at,
    })
}

pub fn history(c: &Catalogue, user: &str, label: &str, release: &str) -> Result<Vec<Version>> {
    let _tx = c.conn().unchecked_transaction()?;
    versions(c, user, label, release, false)
}
fn versions(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    latest: bool,
) -> Result<Vec<Version>> {
    authorize(c, user, label, release)?;
    let mut stmt = c.conn().prepare(
        "SELECT version,snapshot,digest,author,updated_at,id FROM contract_drafts
        WHERE label_id=? AND release_id=? ORDER BY version DESC",
    )?;
    let mut rows = stmt.query(params![label, release])?;
    let mut versions = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(5)?;
        versions.push(Version {
            signatures: signing::trail(c, &id)?,
            id,
            preview: Preview {
                version: row.get(0)?,
                snapshot: serde_json::from_str(&row.get::<_, String>(1)?)?,
                digest: row.get(2)?,
            },
            author: row.get(3)?,
            saved_at: row.get(4)?,
        });
        if latest {
            break;
        }
    }
    Ok(versions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::royalties;

    fn fixture() -> (Catalogue, String, String) {
        let c = Catalogue::open_in_memory("device").unwrap();
        let l = c.ensure_label("Label A").unwrap();
        let r = c
            .create_release(&l, "036000291452", "Title A", "single")
            .unwrap();
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&l])
            .unwrap();
        (c, l, r)
    }
    fn input() -> Input {
        Input {
            template: concat!(
                "# {{title}}\n{{label}} {{upc}} {{rate}} ",
                "{{advance}} {{currency}} {{term_months}} {{territory}}"
            )
            .into(),
            rate: "12,3456".into(),
            advance: "9007199254.740993".into(),
            currency: "EUR".into(),
            term_months: 12,
            territory: "nl be".into(),
        }
    }
    #[test]
    fn recheck_grants_and_release_on_every_operation() {
        let (c, l, r) = fixture();
        let other = c.ensure_label("Label B").unwrap();
        let other_release = c
            .create_release(&other, "4006381333931", "Title B", "single")
            .unwrap();
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'viewer')", [&other])
            .unwrap();
        let p = preview(&c, "owner", &l, &r, input()).unwrap();
        save(&c, "owner", &l, &r, input(), &p.digest).unwrap();
        let p = preview(&c, "owner", &l, &r, input()).unwrap();
        assert!(
            history(&c, "viewer", &other, &other_release)
                .unwrap()
                .is_empty()
        );
        assert!(save(&c, "viewer", &other, &other_release, input(), &p.digest).is_err());
        for (actor, label) in [("viewer", &l), ("owner", &other), ("", &l)] {
            assert!(history(&c, actor, label, &r).is_err());
            assert!(preview(&c, actor, label, &r, input()).is_err());
            assert!(save(&c, actor, label, &r, input(), &p.digest).is_err());
        }
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&other])
            .unwrap();
        assert!(preview(&c, "owner", &other, &r, input()).is_err());
        assert!(history(&c, "owner", &other, &r).is_err());
        c.conn()
            .execute("DELETE FROM contract_owners WHERE label_id=?", [&l])
            .unwrap();
        assert!(save(&c, "owner", &l, &r, input(), &p.digest).is_err());
        assert!(history(&c, "owner", &l, &r).is_err());
        assert!(preview(&c, "owner", &l, &r, input()).is_err());
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&l])
            .unwrap();
        assert_eq!(history(&c, "owner", &l, &r).unwrap().len(), 1);
    }
    #[test]
    fn reject_missing_fields_active_markup_and_inexact_terms() {
        let (c, l, r) = fixture();
        for source in [
            "",
            "{{artist}}",
            "{{catalog_number}}",
            "{{bad}}",
            "{{title}",
            "{{{title}}}",
            "<script>",
            "![x](file:///a)",
            "[x](javascript:x)",
        ] {
            assert!(
                preview(
                    &c,
                    "owner",
                    &l,
                    &r,
                    Input {
                        template: source.into(),
                        ..input()
                    }
                )
                .is_err()
            );
        }
        for value in [
            "-1",
            "1e2",
            "0.0000001",
            "9223372036854.775808",
            "1,000.50",
            "",
        ] {
            assert!(fixed(value, 6).is_none());
        }
        for value in ["100.0001", "0.00001", "-0.1"] {
            assert!(
                amounts(&Input {
                    rate: value.into(),
                    ..input()
                })
                .is_err()
            );
        }
        for bad in [
            Input {
                term_months: 0,
                ..input()
            },
            Input {
                currency: "EU".into(),
                ..input()
            },
            Input {
                territory: "ZZ".into(),
                ..input()
            },
        ] {
            assert!(preview(&c, "owner", &l, &r, bad).is_err());
        }
        let lines = render("{{title}}", &[("title", "# <img> {{rate}}")]).unwrap();
        assert_eq!(lines[0].heading, 0);
        assert_eq!(lines[0].text, "# <img> {{rate}}");
    }

    #[test]
    fn immutable_exact_snapshots_leave_existing_royalties_alone() {
        let (c, l, r) = fixture();
        royalties::set_split(&c, &r, "Payee A", "25", Some("prior")).unwrap();
        let before = c.change_count().unwrap();
        let p = preview(&c, "owner", &l, &r, input()).unwrap();
        assert_eq!(p.snapshot.lines[0].heading, 1);
        assert_eq!(p.snapshot.input.territory, "NL BE");
        assert_eq!(c.change_count().unwrap(), before);
        assert!(history(&c, "owner", &l, &r).unwrap().is_empty());
        let persist = |digest: &str| save(&c, "owner", &l, &r, input(), digest);
        persist(&p.digest).unwrap();
        assert_eq!(c.change_count().unwrap(), before + 1);
        assert!(persist(&p.digest).is_err());
        let next = preview(&c, "owner", &l, &r, input()).unwrap();
        c.update_release(&r, "title", Some("Title B")).unwrap();
        assert!(persist(&next.digest).is_err());
        persist(&preview(&c, "owner", &l, &r, input()).unwrap().digest).unwrap();
        let versions = history(&c, "owner", &l, &r).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].preview.version, 2);
        assert_eq!(versions[0].preview.snapshot.lines[0].text, "Title B");
        assert_eq!(versions[1].preview.snapshot.lines[0].text, "Title A");
        assert_eq!(versions[1].preview.digest, p.digest);
        let count: i64 = c
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM contract_drafts d JOIN changes a
             ON d.id=a.row_id AND d.digest=a.detail WHERE a.author='owner'
             AND d.rate_ppm=123456 AND d.advance_micros=9007199254740993",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
        for sql in [
            "UPDATE contract_drafts SET rate_ppm=0",
            "DELETE FROM contract_drafts",
            "INSERT OR REPLACE INTO contract_drafts SELECT * FROM contract_drafts",
        ] {
            assert!(c.conn().execute(sql, []).is_err());
        }
        let splits = royalties::splits(&c, &r).unwrap();
        assert_eq!(splits.len(), 1);
        assert_eq!(splits[0].share_ppm, 250000);
        assert_eq!(splits[0].contract_id.as_deref(), Some("prior"));
        for table in ["ledger", "statements", "payout_runs", "royalty_lines"] {
            let count: i64 = c
                .conn()
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0);
        }
    }

    #[test]
    fn changed_terms_need_a_new_preview_and_leave_balances_intact() {
        let (c, l, r) = fixture();
        royalties::set_split(&c, &r, "Payee A", "25", None).unwrap();
        let payee = &royalties::splits(&c, &r).unwrap()[0].payee_id;
        // A pre-upgrade manual adjustment remains readable.
        c.conn().execute("INSERT INTO ledger(id,payee_id,release_id,kind,amount_micros,currency,on_date,at,author) VALUES ('old',?,?,'adjustment',42010000,'EUR','2026-01-01','then','device')",params![payee,r]).unwrap();
        let before = royalties::balances(&c, payee).unwrap();
        assert_eq!(before["EUR"], 42_010_000);
        let first = preview(&c, "owner", &l, &r, input()).unwrap();
        let changed = Input {
            rate: "50".into(),
            advance: "0".into(),
            term_months: 6,
            currency: "GBP".into(),
            territory: "Worldwide".into(),
            ..input()
        };
        assert!(save(&c, "owner", &l, &r, changed.clone(), &first.digest).is_err());
        save(&c, "owner", &l, &r, input(), &first.digest).unwrap();
        let second = preview(&c, "owner", &l, &r, changed.clone()).unwrap();
        save(&c, "owner", &l, &r, changed, &second.digest).unwrap();
        let versions = history(&c, "owner", &l, &r).unwrap();
        for (saved, reviewed) in versions.iter().zip([second, first]) {
            assert_eq!(
                serde_json::to_value(&saved.preview).unwrap(),
                serde_json::to_value(reviewed).unwrap()
            );
        }
        assert_eq!(versions.len(), 2);
        assert_eq!(royalties::balances(&c, payee).unwrap(), before);
    }

    #[test]
    fn audit_failure_rolls_back_save() {
        let (c, l, r) = fixture();
        let p = preview(&c, "owner", &l, &r, input()).unwrap();
        c.conn().execute_batch("CREATE TRIGGER reject_log BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(save(&c, "owner", &l, &r, input(), &p.digest).is_err());
        assert!(history(&c, "owner", &l, &r).unwrap().is_empty());
    }

    fn saved(c: &Catalogue, l: &str, r: &str, input: Input) -> String {
        let p = preview(c, "owner", l, r, input.clone()).unwrap();
        save(c, "owner", l, r, input, &p.digest).unwrap();
        p.digest
    }
    #[test]
    fn consent_is_single_use_and_bound_to_current_review() {
        use signing::*;
        let (c, l, r) = fixture();
        let d = saved(&c, &l, &r, input());
        let start = || review(&c, "owner", &l, &r, &d, "Fixture A", "device").unwrap();
        let mut pending = Pending(Some(start()));
        let token = pending.0.as_ref().unwrap().token.clone();
        pending.cancel(&token);
        assert!(pending.sign(&c, "owner", &token, true).is_err());
        let rev = start();
        let token = rev.token.clone();
        let mut pending = Pending(Some(rev));
        assert!(pending.sign(&c, "stranger", &token, true).is_err());
        assert!(pending.sign(&c, "owner", "unrelated", true).is_err());
        assert_eq!(pending.0.as_ref().unwrap().token, token);
        assert!(pending.sign(&c, "owner", &token, false).is_err());
        assert!(pending.sign(&c, "owner", &token, true).is_err());
        let rev = start();
        let token = rev.token.clone();
        c.update_release(&r, "title", Some("Changed")).unwrap();
        assert!(Pending(Some(rev)).sign(&c, "owner", &token, true).is_err());
        assert!(review(&c, "owner", &l, &r, &d, "Fixture A", "device").is_err());
        c.update_release(&r, "title", Some("Title A")).unwrap();
        let rev = start();
        let token = rev.token.clone();
        saved(&c, &l, &r, input());
        assert!(Pending(Some(rev)).sign(&c, "owner", &token, true).is_err());
        assert!(
            history(&c, "owner", &l, &r)
                .unwrap()
                .iter()
                .all(|v| v.signatures.is_empty())
        );
    }

    #[test]
    fn signed_files_are_exact_historical_and_scoped() {
        use signing::*;
        let (c, l, r) = fixture();
        let mut text = input();
        text.template = format!(
            "# Café  A\n{}\n{}End marker",
            "W".repeat(220),
            "test line\n".repeat(55)
        );
        let d = saved(&c, &l, &r, text);
        let start = |name| review(&c, "owner", &l, &r, &d, name, "device-id").unwrap();
        let a = start("Fixture A");
        let b = start("Fixture B");
        let token = a.token.clone();
        let mut pending = Pending(Some(a));
        let signed = pending.sign(&c, "owner", &token, true).unwrap();
        assert!(pending.sign(&c, "owner", &token, true).is_err());
        assert!(review(&c, "owner", &l, &r, &d, "Fixture A", "device-id").is_err());
        let token = b.token.clone();
        assert!(Pending(Some(b)).sign(&c, "owner", &token, true).is_err());
        let s = &signed.signatures[0];
        assert_eq!(s.content_digest, d);
        let digest = &s.pdf_digest;
        let oversized = vec![0; 32 * 1024 * 1024 + 1];
        assert!(verify(&c, "owner", &l, &r, digest, &oversized).is_err());
        let mut pdf = export(&c, "owner", &l, &r, digest).unwrap();
        let parsed = printpdf::PdfDocument::parse(&pdf, &Default::default(), &mut vec![]).unwrap();
        let text = parsed.extract_text().concat().join("");
        for field in [
            "Café  A",
            "End marker",
            "12,3456%",
            "9007199254.740993 EUR",
            "Fixture A",
            "device-id",
            &d,
            &s.signed_at,
        ] {
            assert!(text.contains(field), "{field} missing from {text}");
        }
        assert_eq!(text.matches('W').count(), 220);
        let b = start("Fixture B");
        let token = b.token.clone();
        let second = Pending(Some(b)).sign(&c, "owner", &token, true).unwrap();
        assert_eq!(second.signatures.len(), 2);
        assert!(!verify(&c, "owner", &l, &r, &second.signatures[1].pdf_digest, &pdf).unwrap());
        assert!(verify(&c, "owner", &l, &r, digest, &pdf).unwrap());
        pdf.push(0);
        assert!(!verify(&c, "owner", &l, &r, digest, &pdf).unwrap());
        pdf.pop();
        pdf[12] ^= 1;
        assert!(!verify(&c, "owner", &l, &r, digest, &pdf).unwrap());
        for sql in [
            "UPDATE contract_signatures SET account='x'",
            "DELETE FROM contract_signatures",
            "INSERT OR REPLACE INTO contract_signatures SELECT * FROM contract_signatures",
        ] {
            assert!(c.conn().execute(sql, []).is_err());
        }
        let other = c.ensure_label("Other").unwrap();
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&other])
            .unwrap();
        let other_r = c
            .create_release(&other, "4006381333931", "Other", "single")
            .unwrap();
        assert!(review(&c, "owner", &other, &other_r, &d, "Fixture C", "device").is_err());
        assert!(export(&c, "owner", &other, &other_r, digest).is_err());
        assert!(verify(&c, "owner", &other, &other_r, digest, &pdf).is_err());
        let rev = start("Fixture C");
        let token = rev.token.clone();
        c.conn()
            .execute("DELETE FROM contract_owners WHERE label_id=?", [&l])
            .unwrap();
        assert!(Pending(Some(rev)).sign(&c, "owner", &token, true).is_err());
        assert!(export(&c, "owner", &l, &r, digest).is_err());
        assert!(verify(&c, "owner", &l, &r, digest, &pdf).is_err());
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&l])
            .unwrap();
        saved(&c, &l, &r, input());
        let versions = history(&c, "owner", &l, &r).unwrap();
        assert!(versions[0].signatures.is_empty());
        assert_eq!(versions[1].signatures, second.signatures);
        pdf[12] ^= 1;
        assert!(verify(&c, "owner", &l, &r, digest, &pdf).unwrap());
        // Simulate file corruption outside application controls.
        c.conn()
            .execute_batch(
                "DROP TRIGGER signature_no_edit;
            UPDATE contract_signatures SET pdf=x'00';",
            )
            .unwrap();
        assert!(export(&c, "owner", &l, &r, digest).is_err());
        assert!(verify(&c, "owner", &l, &r, digest, &[0]).is_err());
    }

    #[test]
    fn reject_lossy_pdf_and_rollback_on_audit_failure() {
        use signing::*;
        let (c, l, r) = fixture();
        let mut bad = input();
        bad.template = "Unsupported 🦀".into();
        let d = saved(&c, &l, &r, bad);
        assert!(review(&c, "owner", &l, &r, &d, "Fixture", "device").is_err());
        let d = saved(&c, &l, &r, input());
        let rev = review(&c, "owner", &l, &r, &d, "Fixture", "device").unwrap();
        let token = rev.token.clone();
        c.conn().execute_batch("CREATE TRIGGER reject_log BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'blocked'); END;").unwrap();
        assert!(Pending(Some(rev)).sign(&c, "owner", &token, true).is_err());
        assert!(
            history(&c, "owner", &l, &r).unwrap()[0]
                .signatures
                .is_empty()
        );
    }

    fn signed_terms(c: &Catalogue, l: &str, r: &str, advance: &str) -> String {
        let mut t = input();
        t.advance = advance.into();
        sign_input(c, l, r, t)
    }

    fn sign_input(c: &Catalogue, l: &str, r: &str, t: Input) -> String {
        let digest = preview(c, "owner", l, r, t.clone()).unwrap().digest;
        save(c, "owner", l, r, t, &digest).unwrap();
        let review = signing::review(
            c,
            "owner",
            l,
            r,
            &digest,
            "Different signer",
            "installation",
        )
        .unwrap();
        let token = review.token.clone();
        signing::Pending(Some(review))
            .sign(c, "owner", &token, true)
            .unwrap();
        digest
    }

    #[test]
    fn approval_requires_fresh_owner_review_and_blocks_unverified_advances() {
        let (c, l, r) = fixture();
        let p = royalties::ensure_payee(&c, "Selected").unwrap();
        let mut pending = approval::Pending::default();
        let start = "2027-01-01";
        let unsupported = signed_terms(&c, &l, &r, "1.000001");
        let changes = c.change_count().unwrap();
        let err = pending
            .review(&c, "owner", &l, &r, &unsupported, &p, start)
            .unwrap_err();
        assert!(err.to_string().contains("Verify advance"));
        assert_eq!(changes, c.change_count().unwrap());
        assert!(approval::history(&c, "owner", &l, &r).unwrap().is_empty());
        assert!(royalties::splits(&c, &r).unwrap().is_empty());
        assert!(royalties::entries(&c, &p).unwrap().is_empty());
        assert!(royalties::balances(&c, &p).unwrap().is_empty());
        let d = signed_terms(&c, &l, &r, "0");
        assert!(pending.review(&c, "viewer", &l, &r, &d, &p, start).is_err());
        assert!(
            pending
                .review(&c, "owner", &l, &r, &d, "Different signer", start)
                .is_err()
        );
        assert!(
            pending
                .review(&c, "owner", &l, &r, &d, &p, "2028-02-29")
                .is_err()
        );
        let review = |pending: &mut approval::Pending| {
            pending
                .review(&c, "owner", &l, &r, &d, &p, start)
                .unwrap()
                .0
        };
        let token = review(&mut pending);
        assert!(pending.approve(&c, "owner", &token, false).is_err());
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        let token = review(&mut pending);
        royalties::set_split(&c, &r, "Other", "5", None).unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        let token = review(&mut pending);
        c.conn().execute("DELETE FROM contract_owners", []).unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?,'owner')", [&l])
            .unwrap();
        royalties::set_split(&c, &r, "Other", "90", None).unwrap();
        assert!(pending.review(&c, "owner", &l, &r, &d, &p, start).is_err());
        royalties::set_split(&c, &r, "Other", "5", None).unwrap();
        let token = review(&mut pending);
        c.conn()
            .execute_batch(
                "DROP TRIGGER signature_no_edit; UPDATE contract_signatures SET pdf=x'00'",
            )
            .unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        assert!(approval::history(&c, "owner", &l, &r).unwrap().is_empty());
    }

    #[test]
    fn overlapping_signed_version_leaves_the_original_approval_and_ledger_intact() {
        let (c, l, r) = fixture();
        royalties::set_split(&c, &r, "Selected", "25", None).unwrap();
        let splits = royalties::splits(&c, &r).unwrap();
        let p = &splits[0].payee_id;
        let mut pending = approval::Pending::default();
        let first = signed_terms(&c, &l, &r, "0");
        let token = pending
            .review(&c, "owner", &l, &r, &first, p, "2027-01-01")
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        let next = signed_terms(&c, &l, &r, "0");
        let history = approval::history(&c, "owner", &l, &r).unwrap();
        assert_eq!(history.len(), 1);
        let changes = c.change_count().unwrap();
        for start in ["2026-12-31", "2027-01-01", "2027-12-31"] {
            let err = pending
                .review(&c, "owner", &l, &r, &next, p, start)
                .unwrap_err();
            assert!(err.to_string().contains("overlaps"));
        }
        assert_eq!(changes, c.change_count().unwrap());
        assert_eq!(approval::history(&c, "owner", &l, &r).unwrap(), history);
        assert_eq!(royalties::splits(&c, &r).unwrap(), splits);
        assert!(royalties::entries(&c, p).unwrap().is_empty());
        assert!(royalties::balances(&c, p).unwrap().is_empty());
        assert!(
            pending
                .review(&c, "owner", &l, &r, &next, p, "2028-01-01")
                .is_ok()
        );
    }

    #[test]
    fn incompatible_late_match_stays_unmatched_until_catalogue_correction() {
        use royalties as ro;
        let (c, l, r) = fixture();
        let other = c
            .create_release(&l, "4006381333931", "Other", "single")
            .unwrap();
        ro::set_split(&c, &other, "Other payee", "50", None).unwrap();
        let p = ro::ensure_payee(&c, "Selected").unwrap();
        let d = signed_terms(&c, &l, &r, "0");
        let mut pending = approval::Pending::default();
        let start = "2027-01-01";
        let token = pending
            .review(&c, "owner", &l, &r, &d, &p, start)
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        let map = ro::ReportMapping {
            upc: Some("UPC".into()),
            isrc: Some("ISRC".into()),
            territory: Some("Country".into()),
            net: "Net".into(),
            currency: Some("EUR".into()),
            decimal: '.',
            ..Default::default()
        };
        let text = "UPC,ISRC,Country,Net\n036000291452,,NL,1\n,ZZX9T2699999,US,2\n";
        ro::import_report(&c, "Report", "late.csv", text, start, start, &map).unwrap();
        ro::close_period(&c, start, "2027-01-31").unwrap();
        let old = ro::statements(&c, None).unwrap().remove(0);
        c.add_track(&r, "ZZX9T2699999", "Track", 1).unwrap();
        let summary = ro::rematch_summary(&c).unwrap();
        assert_eq!((summary.matched, summary.blocked), (0, 1));
        let error = summary.first_conflict.unwrap();
        assert!(error.contains("late.csv") && error.contains(&r) && error.contains("Country US"));
        assert_eq!(ro::reports(&c).unwrap()[0].unmatched, 1);
        // A bad late match cannot block another report or change an issued line.
        let text = "UPC,ISRC,Country,Net\n4006381333931,,US,3\n";
        ro::import_report(
            &c,
            "Report",
            "new.csv",
            text,
            "2027-02-01",
            "2027-02-01",
            &map,
        )
        .unwrap();
        assert_eq!(
            ro::close_period(&c, "2027-02-01", "2027-02-28")
                .unwrap()
                .statements,
            1
        );
        c.remove_track(&r, 1, 1).unwrap();
        c.add_track(&other, "ZZX9T2699999", "Track", 1).unwrap();
        assert_eq!(ro::rematch(&c).unwrap(), 1);
        assert_eq!(ro::rematch(&c).unwrap(), 0);
        assert_eq!(
            ro::close_period(&c, "2027-03-01", "2027-03-31")
                .unwrap()
                .statements,
            1
        );
        assert_eq!(ro::statements(&c, Some(&p)).unwrap(), vec![old]);
        let other_id = &ro::splits(&c, &other).unwrap()[0].payee_id;
        assert_eq!(ro::balances(&c, other_id).unwrap()["EUR"], 2_500_000);
    }

    #[test]
    fn mixed_statement_keeps_manual_store_even_when_its_share_rounds_to_zero() {
        use royalties as ro;
        let (c, l, r) = fixture();
        ro::set_split(&c, &r, "Selected", "50", None).unwrap();
        let p = ro::splits(&c, &r).unwrap()[0].payee_id.clone();
        let d = signed_terms(&c, &l, &r, "0");
        let mut pending = approval::Pending::default();
        let token = pending
            .review(&c, "owner", &l, &r, &d, &p, "2027-01-01")
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        sale(&c, "2026-12-15", "0.000001");
        sale(&c, "2027-01-01", "0.000009");
        ro::close_period(&c, "2026-12-01", "2027-01-31").unwrap();
        let statement = ro::statements(&c, None).unwrap().remove(0);
        let lines = ro::statement_lines(&c, &statement.id).unwrap();
        assert_eq!(statement.earned_micros, 1);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().any(|line| line.amount_micros == 0
            && line.net_micros == 1
            && line.share_ppm == 500000));
        sale(&c, "2026-12-16", "0.000000");
        assert_eq!(
            ro::close_period(&c, "2027-02-01", "2027-02-28")
                .unwrap()
                .statements,
            0
        );
        // The pre-approval binary must fail both its close and its PDF lookup.
        assert!(
            c.conn()
                .prepare("SELECT max(period_end) FROM royalty_periods")
                .is_err()
        );
        assert!(
            c.conn()
                .prepare(
                    "SELECT * FROM statements s JOIN royalty_periods p ON p.id=s.royalty_period_id"
                )
                .is_err()
        );
    }

    fn pdf_text(c: &Catalogue, id: &str) -> String {
        let bytes = royalties::statement_pdf(c, id).unwrap();
        let pdf = printpdf::PdfDocument::parse(&bytes, &Default::default(), &mut vec![]).unwrap();
        pdf.extract_text()
            .concat()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn sale(c: &Catalogue, day: &str, value: &str) {
        report(c, day, "036000291452", "NL", value, "EUR")
    }

    fn report(c: &Catalogue, day: &str, upc: &str, country: &str, value: &str, currency: &str) {
        let map = royalties::ReportMapping {
            upc: Some("UPC".into()),
            territory: Some("Country".into()),
            net: "Net".into(),
            currency: None,
            decimal: '.',
            isrc: None,
            store: None,
            units: None,
            gross: None,
            fee_percent: None,
            currency_column: Some("Currency".into()),
        };
        let text = format!("UPC,Country,Net,Currency\n{upc},{country},{value},{currency}\n");
        royalties::import_report(c, "Report", "report.csv", &text, day, day, &map).unwrap();
    }

    #[test]
    fn signed_advance_scopes_corrections_and_carries_once() {
        use royalties as ro;
        let (c, l, a) = fixture();
        let other = c.ensure_label("Label B").unwrap();
        let b = c
            .create_release(&other, "4006381333931", "Title B", "single")
            .unwrap();
        let p = ro::ensure_payee(&c, "Selected").unwrap();
        let issue =
            |release| ro::add_entry(&c, &p, release, "advance", "80", "EUR", "2026-12-01", None);
        assert!(issue(Some(&a)).is_err());
        c.conn()
            .execute("INSERT INTO recoupment_labels VALUES (?)", [&l])
            .unwrap();
        assert_eq!(
            ro::recoupment_releases(&c).unwrap(),
            std::slice::from_ref(&a)
        );
        assert!(issue(Some(&b)).is_err());
        assert!(issue(None).is_err());
        assert!(
            ro::add_entry(
                &c,
                &p,
                Some(&a),
                "adjustment",
                "1",
                "EUR",
                "2026-12-01",
                Some("verified")
            )
            .is_err()
        );
        let entry = issue(Some(&a)).unwrap();
        let through = "2026-12-31";
        ro::close_period(&c, "2026-12-01", through).unwrap();
        let mut terms = input();
        terms.rate = "50".into();
        terms.advance = "80".into();
        terms.term_months = 3;
        let first = sign_input(&c, &l, &a, terms.clone());
        let evidence = approval::Evidence {
            entry,
            payment_ref: "synthetic".into(),
            history_ref: "synthetic".into(),
            paid: "80".into(),
            recouped: "0".into(),
            remaining: "80".into(),
            through: through.into(),
        };
        let mut pending = approval::Pending::default();
        let token = pending
            .review_with_evidence(
                &c,
                "owner",
                &l,
                &a,
                &first,
                &p,
                "2027-01-01",
                Some(evidence),
            )
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        ro::set_split(&c, &a, "Unrelated", "10", None).unwrap();
        sale(&c, "2027-01-02", "100.01");
        report(&c, "2027-01-03", "036000291452", "BE", "20.01", "EUR");
        let close = || ro::close_period(&c, "2027-01-01", "2027-01-31");
        c.conn()
            .execute("DELETE FROM recoupment_labels", [])
            .unwrap();
        assert!(close().is_err());
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], -80_000_000);
        c.conn()
            .execute("INSERT INTO recoupment_labels VALUES (?)", [&l])
            .unwrap();
        close().unwrap();
        assert!(close().is_err());
        let jan = ro::statements(&c, Some(&p)).unwrap().remove(0);
        assert_eq!(
            (jan.earned_micros, jan.closing_micros),
            (60_010_000, -19_990_000)
        );
        let pdf = pdf_text(&c, &jan.id);
        c.conn()
            .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [&other])
            .unwrap();
        let mut us = terms.clone();
        us.advance = "0".into();
        us.territory = "US".into();
        us.term_months = 2;
        let independent = sign_input(&c, &other, &b, us.clone());
        let token = pending
            .review(&c, "owner", &other, &b, &independent, &p, "2027-02-01")
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        report(&c, "2027-02-02", "4006381333931", "US", "40.01", "EUR");
        sale(&c, "2027-01-02", "-2");
        // A pre-upgrade manual adjustment cannot hitch a ride on a valid correction.
        c.conn().execute("INSERT INTO ledger(id,payee_id,release_id,kind,amount_micros,currency,on_date,at,author) VALUES ('old',?,?,'adjustment',1000000,'EUR','2027-02-01','then','device')",params![p,a]).unwrap();
        assert!(ro::close_period(&c, "2027-02-01", "2027-02-28").is_err());
        ro::remove_entry(&c, "old").unwrap();
        ro::close_period(&c, "2027-02-01", "2027-02-28").unwrap();
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], -20_990_000);
        let feb = ro::statements(&c, Some(&p)).unwrap().remove(0);
        assert_eq!(
            (feb.earned_micros, feb.closing_micros),
            (-1_000_000, -20_990_000)
        );
        assert_eq!(feb.separate.len(), 1);
        assert_eq!(feb.separate[0].closing_micros, 20_005_000);
        assert_eq!(feb.separate[0].totals[2], "20,00 EUR");
        let feb_pdf = pdf_text(&c, &feb.id);
        for value in ["-20,99 EUR", "20,00 EUR", "4006381333931"] {
            assert!(feb_pdf.contains(value), "{feb_pdf}");
        }
        // A payee with an outstanding advance does not participate in this
        // run and must not prevent an unrelated, eligible payee being listed.
        let run = ro::prepare_payout(&c, "EUR", "0").unwrap();
        assert_eq!(run.items.len(), 1);
        assert_eq!(run.items[0].payee, "Unrelated");
        ro::discard_payout(&c, &run.id).unwrap();

        let mut amend = |label: &str, release: &str, parent: &str, start: &str, mut t: Input| {
            t.advance = "0".into();
            t.term_months = 2;
            t.template
                .push_str(&format!("\nSupersedes SHA-256 {parent} from {start}"));
            let digest = sign_input(&c, label, release, t);
            let token = pending
                .review(&c, "owner", label, release, &digest, &p, start)
                .unwrap()
                .0;
            pending.approve(&c, "owner", &token, true).unwrap();
            digest
        };
        let amendment = amend(&l, &a, &first, "2027-03-01", terms.clone());
        let independent_amendment = amend(&other, &b, &independent, "2027-03-01", us.clone());
        report(&c, "2027-02-02", "4006381333931", "US", "-0.01", "EUR");
        sale(&c, "2027-03-02", "2");
        ro::close_period(&c, "2027-03-01", "2027-03-31").unwrap();
        let mar = ro::statements(&c, Some(&p)).unwrap().remove(0);
        assert_eq!(
            (mar.opening_micros, mar.charged_micros, mar.closing_micros),
            (-20_990_000, 0, -19_990_000)
        );
        assert_eq!(
            (
                mar.separate[0].opening_micros,
                mar.separate[0].earned_micros,
                mar.separate[0].closing_micros
            ),
            (20_005_000, -5_000, 20_000_000)
        );
        assert_eq!(
            mar.separate[0].original_draft,
            feb.separate[0].original_draft
        );
        c.conn()
            .execute("DELETE FROM recoupment_labels", [])
            .unwrap();
        assert_eq!(pdf_text(&c, &feb.id), feb_pdf);
        assert_eq!(ro::statements(&c, Some(&p)).unwrap()[1], feb);
        c.conn()
            .execute("INSERT INTO recoupment_labels VALUES (?)", [&l])
            .unwrap();
        assert!(
            c.conn()
                .execute(
                    "UPDATE ledger SET amount_micros=0 WHERE statement_id=? AND release_id=?",
                    params![feb.id, b]
                )
                .is_err()
        );
        assert_eq!(
            ro::payees(&c).unwrap()[0].separate[0].closing_micros,
            20_000_000
        );
        // Both originals expire in April. Only their March successors
        // overlap the next amendments, but neither balance may change identity.
        amend(&l, &a, &amendment, "2027-04-01", terms);
        amend(&other, &b, &independent_amendment, "2027-04-01", us);
        sale(&c, "2027-04-03", "4");
        report(&c, "2027-04-03", "4006381333931", "US", "6", "EUR");
        ro::close_period(&c, "2027-04-01", "2027-04-30").unwrap();
        let apr = ro::statements(&c, Some(&p)).unwrap().remove(0);
        assert_eq!(apr.closing_micros, -17_990_000);
        assert_eq!(apr.separate.len(), 1);
        assert_eq!(
            apr.separate[0].original_draft,
            feb.separate[0].original_draft
        );
        assert_eq!(
            (
                apr.separate[0].opening_micros,
                apr.separate[0].closing_micros
            ),
            (20_000_000, 23_000_000)
        );
        sale(&c, "2027-05-01", "40");
        ro::close_period(&c, "2027-05-01", "2027-05-31").unwrap();
        let may = ro::statements(&c, Some(&p)).unwrap().remove(0);
        assert_eq!(may.closing_micros, 2_010_000);
        assert!(ro::prepare_payout(&c, "EUR", "0").is_err());
        let above = ro::prepare_payout(&c, "EUR", "3").unwrap();
        assert_eq!(above.items.len(), 1);
        assert_eq!(above.items[0].payee, "Unrelated");
        ro::discard_payout(&c, &above.id).unwrap();
        ro::set_split(&c, &b, "Selected", "50", None).unwrap();
        report(&c, "2027-06-02", "4006381333931", "US", "40.03", "EUR");
        assert!(ro::close_period(&c, "2027-06-01", "2027-06-30").is_err());
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], may.closing_micros);
        assert_eq!(pdf_text(&c, &jan.id), pdf);
        // A valid new sale cannot legitimise mixed legacy history.
        let open = ro::reports(&c)
            .unwrap()
            .into_iter()
            .find(|r| !r.closed)
            .unwrap();
        ro::remove_report(&c, &open.id).unwrap();
        c.conn()
            .execute(
                "UPDATE ledger SET release_id=? WHERE statement_id=? AND kind='royalty' AND release_id=?",
                params![b, mar.id,a],
            )
            .unwrap();
        sale(&c, "2027-05-03", "3");
        assert!(ro::close_period(&c, "2027-06-01", "2027-06-30").is_err());
    }

    #[test]
    fn separate_currency_totals_carry_exact_micros_without_payment() {
        use royalties as ro;
        let (c, _, b) = fixture();
        ro::set_split(&c, &b, "Selected", "50", None).unwrap();
        for (currency, value) in [("EUR", "40.01"), ("USD", "30.03")] {
            report(&c, "2027-01-01", "036000291452", "US", value, currency);
        }
        ro::close_period(&c, "2027-01-01", "2027-01-31").unwrap();
        for st in ro::statements(&c, None).unwrap() {
            let display = if st.currency == "EUR" {
                "20,00 EUR"
            } else {
                "15,02 USD"
            };
            assert_eq!(st.totals[4], display);
            assert!(pdf_text(&c, &st.id).contains(display));
            report(&c, "2027-02-01", "036000291452", "US", "0.01", &st.currency);
        }
        ro::close_period(&c, "2027-02-01", "2027-02-28").unwrap();
        let all = ro::statements(&c, None).unwrap();
        assert_eq!(all.len(), 4);
        for st in &all[..2] {
            let exact = if st.currency == "EUR" {
                20_005_000
            } else {
                15_015_000
            };
            assert_eq!(
                (st.opening_micros, st.paid_micros, st.closing_micros),
                (exact, 0, exact + 5000)
            );
        }
    }

    #[test]
    fn issued_advance_requires_exact_history_and_never_charges_twice() {
        use royalties as ro;
        let (c, l, r) = fixture();
        ro::set_split(&c, &r, "Selected", "50", None).unwrap();
        let p = ro::splits(&c, &r).unwrap()[0].payee_id.clone();
        let other = ro::ensure_payee(&c, "Other").unwrap();
        c.conn()
            .execute("INSERT INTO recoupment_labels VALUES (?)", [&l])
            .unwrap();
        let paid = "1.000001";
        let d = signed_terms(&c, &l, &r, paid);
        let entry =
            ro::add_entry(&c, &p, Some(&r), "advance", paid, "EUR", "2026-12-01", None).unwrap();
        let usd =
            ro::add_entry(&c, &p, Some(&r), "advance", paid, "USD", "2026-12-01", None).unwrap();
        let through = "2026-12-31";
        let start = "2027-01-01";

        ro::close_period(&c, "2026-12-01", through).unwrap();
        let old = ro::statements(&c, None).unwrap();
        let e = approval::Evidence {
            entry,
            payment_ref: "payment-record".into(),
            history_ref: "statement-record".into(),
            paid: paid.into(),
            recouped: "0".into(),
            remaining: paid.into(),
            through: through.into(),
        };
        let mut pending = approval::Pending::default();
        let mut review = |who: &str, ev: approval::Evidence| {
            pending
                .review_with_evidence(&c, "owner", &l, &r, &d, who, start, Some(ev))
                .map(|r| r.0)
        };
        assert!(review(&other, e.clone()).is_err());
        for bad in [
            approval::Evidence {
                entry: usd,
                ..e.clone()
            },
            approval::Evidence {
                payment_ref: String::new(),
                ..e.clone()
            },
            approval::Evidence {
                history_ref: String::new(),
                ..e.clone()
            },
            approval::Evidence {
                recouped: "".into(),
                ..e.clone()
            },
            approval::Evidence {
                recouped: "0.500001".into(),
                remaining: "0.5".into(),
                ..e.clone()
            },
            approval::Evidence {
                through: "2026-12-30".into(),
                ..e.clone()
            },
            approval::Evidence {
                paid: "1".into(),
                ..e.clone()
            },
        ] {
            assert!(review(&p, bad).is_err());
        }
        let token = review(&p, e.clone()).unwrap();
        let extra = ro::add_entry(&c, &p, Some(&r), "advance", "1", "EUR", start, None).unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        ro::remove_entry(&c, &extra).unwrap();
        let token = pending
            .review_with_evidence(&c, "owner", &l, &r, &d, &p, start, Some(e.clone()))
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        let next = signed_terms(&c, &l, &r, paid);
        assert!(
            pending
                .review_with_evidence(&c, "owner", &l, &r, &next, &p, "2028-01-01", Some(e))
                .is_err()
        );
        assert_eq!(ro::statements(&c, None).unwrap(), old);
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], -1000001);
        sale(&c, start, "1.000009");
        ro::close_period(&c, start, "2027-01-31").unwrap();
        let statement = ro::statements(&c, None).unwrap().remove(0);
        assert_eq!(
            (statement.charged_micros, statement.closing_micros),
            (0, -876544)
        );
        let text = pdf_text(&c, &statement.id);
        for value in ["1.000001", &d] {
            assert!(text.contains(value), "{text}");
        }
        assert!(!text.contains("payment-record"));
        sale(&c, "2027-01-02", "-0.000001");
        ro::close_period(&c, "2027-02-01", "2027-02-28").unwrap();
        let balances = ro::balances(&c, &p).unwrap();
        assert_eq!((balances["EUR"], balances["USD"]), (-876545, -1000001));
        assert!(ro::balances(&c, &other).unwrap().is_empty());
        assert_eq!(approval::history(&c, "owner", &l, &r).unwrap().len(), 1);
        // The live ledger and immutable owner record must still agree.
        c.conn()
            .execute(
                "UPDATE ledger SET note='changed' WHERE kind='advance' AND currency='EUR'",
                [],
            )
            .unwrap();
        assert!(approval::history(&c, "owner", &l, &r).is_err());
        assert_eq!(pdf_text(&c, &statement.id), text);
    }

    #[test]
    fn signed_amendment_only_replaces_the_named_payee_and_interval() {
        use royalties as ro;
        let (c, l, r) = fixture();
        let p = ro::ensure_payee(&c, "Selected").unwrap();
        let other = ro::ensure_payee(&c, "Other").unwrap();
        let mut pending = approval::Pending::default();
        let first = signed_terms(&c, &l, &r, "0");
        let token = pending
            .review(&c, "owner", &l, &r, &first, &p, "2027-01-01")
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        let mut t = input();
        t.advance = "0".into();
        t.rate = "50".into();
        t.term_months = 2;
        let start = "2027-03-01";
        t.template
            .push_str(&format!("\nSupersedes SHA-256 {first} from {start}"));
        let mut outside = t.clone();
        outside.territory = "Worldwide".into();
        let mismatched = sign_input(&c, &l, &r, outside);
        assert!(
            pending
                .review(&c, "owner", &l, &r, &mismatched, &p, start)
                .is_err()
        );
        let mut unknown = t.clone();
        unknown.template = unknown.template.replace(&first, &"0".repeat(64));
        let unknown = sign_input(&c, &l, &r, unknown);
        assert!(
            pending
                .review(&c, "owner", &l, &r, &unknown, &p, start)
                .is_err()
        );
        let mut wrong = t.clone();
        wrong.currency = "USD".into();
        let invalid = sign_input(&c, &l, &r, wrong);
        assert!(
            pending
                .review(&c, "owner", &l, &r, &invalid, &p, start)
                .is_err()
        );
        let d = sign_input(&c, &l, &r, t.clone());
        assert!(
            pending
                .review(&c, "owner", &l, &r, &d, &other, start)
                .is_err()
        );
        assert!(
            pending
                .review(&c, "owner", &l, &r, &d, &p, "2027-03-02")
                .is_err()
        );
        let token = pending
            .review(&c, "owner", &l, &r, &d, &p, start)
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        let ambiguous = sign_input(&c, &l, &r, t);
        assert!(
            pending
                .review(&c, "owner", &l, &r, &ambiguous, &p, start)
                .is_err()
        );
        sale(&c, start, "1");
        ro::close_period(&c, "2027-01-01", "2027-04-30").unwrap();
        let issued = ro::statements(&c, None).unwrap().remove(0);
        assert_eq!(issued.earned_micros, 500000);
        let pdf = pdf_text(&c, &issued.id);
        assert!(pdf.contains(&d) && pdf.contains(&first) && pdf.contains("Supersedes"));
        sale(&c, "2027-02-28", "-1");
        sale(&c, "2027-04-30", "-2");
        sale(&c, "2027-05-01", "3");
        ro::close_period(&c, "2027-05-01", "2027-05-31").unwrap();
        assert_eq!(
            ro::balances(&c, &p).unwrap()["EUR"],
            500000 - 1000000 + 246912
        );
        assert_eq!(pdf_text(&c, &issued.id), pdf);
        assert_eq!(approval::history(&c, "owner", &l, &r).unwrap().len(), 2);
    }

    #[test]
    fn approved_periods_preserve_prior_statements_round_reversals_and_audit() {
        use royalties as ro;
        let (c, l, r) = fixture();
        ro::set_split(&c, &r, "Selected", "50", None).unwrap();
        let p = ro::splits(&c, &r).unwrap()[0].payee_id.clone();
        let d = signed_terms(&c, &l, &r, "0");
        sale(&c, "2026-12-01", "1");
        ro::close_period(&c, "2026-12-01", "2026-12-31").unwrap();
        let old = ro::statements(&c, None).unwrap().remove(0);
        assert_eq!(old.earned_micros, 500000);
        let mut pending = approval::Pending::default();
        assert!(
            pending
                .review(&c, "owner", &l, &r, &d, &p, "2026-12-31")
                .is_err()
        );
        let start = "2027-01-01";
        let token = pending
            .review(&c, "owner", &l, &r, &d, &p, start)
            .unwrap()
            .0;
        pending.approve(&c, "owner", &token, true).unwrap();
        assert!(pending.approve(&c, "owner", &token, true).is_err());
        assert!(pending.review(&c, "owner", &l, &r, &d, &p, start).is_err());
        assert!(ro::set_split(&c, &r, "Other", "90", None).is_err());
        assert_eq!(approval::history(&c, "owner", &l, &r).unwrap().len(), 1);
        assert!(
            c.conn()
                .execute("DELETE FROM royalty_approvals", [])
                .is_err()
        );
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], 500000);
        sale(&c, start, "1.000009");
        c.conn().execute("UPDATE sales_reports SET period_start='2026-12-31' WHERE royalty_period_id IS NULL",[]).unwrap();
        assert!(ro::close_period(&c, start, "2027-01-31").is_err());
        c.conn()
            .execute(
                "UPDATE sales_reports SET period_start=period_end WHERE royalty_period_id IS NULL",
                [],
            )
            .unwrap();
        for update in ["territory=NULL", "territory='US'", "currency='USD'"] {
            c.conn()
                .execute(
                    &format!("UPDATE sales SET {update} WHERE royalty_period_id IS NULL"),
                    [],
                )
                .unwrap();
            assert!(ro::close_period(&c, start, "2027-01-31").is_err());
            c.conn().execute("UPDATE sales SET territory='NL',currency='EUR' WHERE royalty_period_id IS NULL",[]).unwrap();
        }
        ro::close_period(&c, start, "2027-01-31").unwrap();
        let current = ro::statements(&c, None)
            .unwrap()
            .into_iter()
            .find(|s| s.id != old.id)
            .unwrap();
        assert_eq!(current.opening_micros, 500000);
        assert_eq!(current.earned_micros, 123457);
        assert!(
            ro::statement_breakdown(&c, &old.id).unwrap()[0]
                .terms
                .is_none()
        );
        let terms = ro::statement_breakdown(&c, &current.id)
            .unwrap()
            .remove(0)
            .terms
            .unwrap();
        assert!(terms.contains(&d));
        let text = pdf_text(&c, &current.id);
        for expected in [
            "0,123457 EUR",
            "12.3456%",
            "01-01-2027 to 01-01-2028",
            &d,
            &history(&c, "owner", &l, &r).unwrap()[0].signatures[0].pdf_digest,
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
        sale(&c, "2027-01-02", "-0.000001");
        sale(&c, "2026-12-15", "0.000004");
        ro::close_period(&c, "2028-01-01", "2028-01-31").unwrap();
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], 623458);
        let mixed = ro::statements(&c, None)
            .unwrap()
            .into_iter()
            .find(|s| s.period_end == "2028-01-31")
            .unwrap();
        assert_eq!(
            (
                mixed.opening_micros,
                mixed.earned_micros,
                mixed.closing_micros
            ),
            (623457, 1, 623458)
        );
        let lines = ro::statement_lines(&c, &mixed.id).unwrap();
        assert_eq!(lines.len(), 2);
        assert!(
            lines
                .iter()
                .any(|line| line.amount_micros == -1 && line.share_ppm == 123456)
        );
        assert!(
            lines
                .iter()
                .any(|line| line.amount_micros == 2 && line.share_ppm == 500000)
        );
        let breakdown = ro::statement_breakdown(&c, &mixed.id).unwrap();
        assert_eq!(breakdown.len(), 2);
        assert!(
            breakdown
                .iter()
                .any(|row| row.artist == "-0,000001 EUR" && row.terms.as_ref() == Some(&terms))
        );
        assert!(
            breakdown
                .iter()
                .any(|row| row.artist == "0,000002 EUR" && row.terms.is_none())
        );
        let text = pdf_text(&c, &mixed.id);
        for row in breakdown {
            assert!(text.contains(&row.artist), "{text}");
        }
        assert_eq!(text.matches(&d).count(), 1);
        sale(&c, "2028-01-01", "2");
        ro::close_period(&c, "2028-02-01", "2028-02-29").unwrap();
        assert_eq!(ro::balances(&c, &p).unwrap()["EUR"], 1623458);
        let issued = ro::statements(&c, None).unwrap();
        assert!(issued.contains(&old) && issued.contains(&current) && issued.contains(&mixed));
        assert_eq!(
            ro::statement_breakdown(&c, &current.id).unwrap()[0]
                .terms
                .as_ref(),
            Some(&terms)
        );
    }
}
