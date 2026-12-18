//! Evidence of agreement to manual shares. Never consumed by royalty calculations.
use super::{authorize, hash, invalid};
use crate::{Catalogue, Result, db, royalties};
use rusqlite::params;
use serde::{Deserialize, Serialize};

pub(crate) const MIGRATION: &str = r#"
CREATE TABLE split_signatures (
    id TEXT PRIMARY KEY,
    label_id TEXT NOT NULL,
    release_id TEXT NOT NULL,
    digest TEXT NOT NULL,
    snapshot TEXT NOT NULL CHECK(json_valid(snapshot)),
    payee_id TEXT NOT NULL,
    declared_name TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    FOREIGN KEY(label_id, release_id) REFERENCES releases(label_id, id),
    UNIQUE(digest, payee_id)
) STRICT;
CREATE TRIGGER split_no_replace BEFORE INSERT ON split_signatures
WHEN EXISTS(SELECT 1 FROM split_signatures WHERE id=NEW.id OR
    (digest=NEW.digest AND payee_id=NEW.payee_id))
BEGIN SELECT RAISE(ABORT,'Already signed'); END;
CREATE TRIGGER split_no_edit BEFORE UPDATE ON split_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;
CREATE TRIGGER split_no_delete BEFORE DELETE ON split_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;
"#;

// Preserve receipts from pre-confirmation preview builds without implying owner verification.
pub(crate) const CONFIRMATION: &str = r#"
ALTER TABLE split_signatures ADD COLUMN submitted_at TEXT;
ALTER TABLE split_signatures ADD COLUMN confirmation_code TEXT;
CREATE TRIGGER require_confirmation BEFORE INSERT ON split_signatures
WHEN NEW.submitted_at IS NULL OR NEW.confirmation_code IS NULL
BEGIN SELECT RAISE(ABORT,'Owner confirmation required'); END;
"#;

#[derive(Serialize, Deserialize)]
pub struct Sheet {
    label_id: String,
    release_id: String,
    revision: i64,
    label: String,
    title: String,
    upc: String,
    pub shares: Vec<royalties::Split>,
    remainder: i64,
    consent: String,
}

impl Sheet {
    pub fn digest(&self) -> Result<String> {
        Ok(hash(&serde_json::to_vec(self)?))
    }
    /// Only the visible terms travel to the phone. Keep local IDs on the Mac.
    pub fn terms(&self) -> serde_json::Value {
        let shares: Vec<_> = self
            .shares
            .iter()
            .map(|row| serde_json::json!({"payee":row.payee,"share_ppm":row.share_ppm}))
            .collect();
        serde_json::json!({"label":self.label,"title":self.title,"upc":self.upc,"shares":shares,"remainder":self.remainder,"consent":self.consent})
    }
    pub fn payee(&self, id: &str) -> Result<&str> {
        self.shares
            .iter()
            .find(|s| s.payee_id == id)
            .map(|s| s.payee.as_str())
            .ok_or_else(|| invalid("Unknown collaborator."))
    }
}

pub fn current(c: &Catalogue, user: &str, label: &str, release: &str) -> Result<Sheet> {
    authorize(c, user, label, release)?;
    let (label_name, title, upc, revision) = c.conn().query_row(
        "SELECT l.name,r.title,r.upc, (SELECT coalesce(max(seq),0) FROM changes
        WHERE table_name='royalty_splits' AND row_id=r.id)
        FROM releases r JOIN labels l ON l.id=r.label_id WHERE l.id=? AND r.id=?",
        [label, release],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let shares = royalties::splits(c, release)?;
    let mut remainder = 1_000_000;
    for s in &shares {
        if !(1..=remainder).contains(&s.share_ppm) {
            return Err(invalid(
                "Check the manual shares. They must be positive and total at most 100%.",
            ));
        }
        remainder -= s.share_ppm;
    }
    let consent="I agree to these manual shares of release net receipts, including the label remainder. Approved contracts may override manual rates. Signing does not change royalties.".into();
    Ok(Sheet {
        label_id: label.into(),
        release_id: release.into(),
        revision,
        label: label_name,
        title,
        upc,
        shares,
        remainder,
        consent,
    })
}

#[derive(Serialize)]
pub struct Receipt {
    digest: String,
    sheet: Sheet,
    payee_id: String,
    name: String,
    signed_at: String,
    submitted_at: Option<String>,
    confirmation_code: Option<String>,
    owner: String,
}

pub fn history(c: &Catalogue, user: &str, label: &str, release: &str) -> Result<Vec<Receipt>> {
    authorize(c, user, label, release)?;
    let mut stmt = c.conn().prepare(
        "SELECT digest,snapshot,payee_id,declared_name,updated_at,author,submitted_at,confirmation_code
    FROM split_signatures WHERE label_id=? AND release_id=? ORDER BY updated_at DESC",
    )?;
    let mut rows = stmt.query([label, release])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let sheet: Sheet = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let digest: String = row.get(0)?;
        let payee_id: String = row.get(2)?;
        if sheet.digest()? != digest
            || sheet.label_id != label
            || sheet.release_id != release
            || sheet.payee(&payee_id)? != row.get::<_, String>(3)?
        {
            return Err(invalid("Split signature history is inconsistent."));
        }
        result.push(Receipt {
            digest,
            sheet,
            payee_id,
            name: row.get(3)?,
            signed_at: row.get(4)?,
            owner: row.get(5)?,
            submitted_at: row.get(6)?,
            confirmation_code: row.get(7)?,
        });
    }
    Ok(result)
}

/// Only constructed after explicit consent. Dropping this value rejects the submission.
#[derive(Serialize)]
pub struct Submission {
    name: String,
    digest: String,
    code: String,
    submitted_at: String,
    #[serde(skip)]
    payee: String,
    #[serde(skip)]
    owner: String,
}

impl Submission {
    pub fn new(
        sheet: &Sheet,
        owner: &str,
        payee: &str,
        name: &str,
        consent: bool,
        nonce: [u8; 32],
    ) -> Result<Self> {
        if !consent || name.trim().is_empty() || sheet.payee(payee)? != name {
            return Err(invalid("Enter the invited name and confirm agreement."));
        }
        let digest = sheet.digest()?;
        let submitted_at = db::now();
        let binding = serde_json::to_vec(&(&digest, owner, payee, name, &submitted_at, nonce))?;
        let code = hash(&binding)[..8].to_ascii_uppercase();
        Ok(Self {
            name: name.into(),
            digest,
            code,
            submitted_at,
            payee: payee.into(),
            owner: owner.into(),
        })
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn confirm(
        self,
        c: &Catalogue,
        user: &str,
        expected: &Sheet,
        code: &str,
        verified: bool,
    ) -> Result<()> {
        if !verified || self.owner != user || self.code != code || expected.digest()? != self.digest
        {
            return Err(invalid(
                "Check the signer, code and exact shares together in person.",
            ));
        }
        let tx = c.conn().unchecked_transaction()?;
        let sheet = current(c, user, &expected.label_id, &expected.release_id)?;
        let digest = sheet.digest()?;
        if digest != self.digest || sheet.payee(&self.payee)? != self.name {
            return Err(invalid("The submitted sheet changed."));
        }
        let id = db::new_id();
        let at = db::now();
        tx.execute(
            "INSERT INTO split_signatures VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                sheet.label_id,
                sheet.release_id,
                digest,
                serde_json::to_string(&sheet)?,
                self.payee,
                self.name,
                at,
                user,
                self.submitted_at,
                self.code
            ],
        )?;
        tx.execute(
            "INSERT INTO changes (at,author,table_name,row_id,op,detail)
         VALUES (?,?,'split_signatures',?,'insert',?)",
            params![at, user, id, digest],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sign(
        c: &Catalogue,
        user: &str,
        sheet: &Sheet,
        payee: &str,
        name: &str,
        consent: bool,
    ) -> Result<()> {
        let submission = Submission::new(sheet, user, payee, name, consent, [0; 32])?;
        let code = submission.code.clone();
        submission.confirm(c, user, sheet, &code, true)
    }
    #[test]
    fn phone_consent_waits_for_matching_owner_confirmation() {
        let c = Catalogue::open_in_memory("fixture").unwrap();
        let label = c.ensure_label("A").unwrap();
        let release = c
            .create_release(&label, "036000291452", "Song", "single")
            .unwrap();
        for user in ["owner", "other"] {
            c.conn()
                .execute(
                    "INSERT INTO contract_owners VALUES (?,?)",
                    [label.as_str(), user],
                )
                .unwrap();
        }
        royalties::set_split(&c, &release, "One", "50", None).unwrap();
        let sheet = current(&c, "owner", &label, &release).unwrap();
        let submit = |seed| {
            Submission::new(
                &sheet,
                "owner",
                &sheet.shares[0].payee_id,
                "One",
                true,
                [seed; 32],
            )
            .unwrap()
        };
        let before = c.change_count().unwrap();
        let pending = submit(1);
        let code = pending.code.clone();
        assert_eq!(code.len(), 8);
        assert!(history(&c, "owner", &label, &release).unwrap().is_empty());
        assert!(pending.confirm(&c, "owner", &sheet, &code, false).is_err());
        assert!(submit(2).confirm(&c, "owner", &sheet, &code, true).is_err());
        let other = submit(3);
        let code = other.code.clone();
        assert!(other.confirm(&c, "other", &sheet, &code, true).is_err());
        assert_eq!(c.change_count().unwrap(), before);
        let pending = submit(4);
        let code = pending.code.clone();
        pending.confirm(&c, "owner", &sheet, &code, true).unwrap();
        let receipts = history(&c, "owner", &label, &release).unwrap();
        assert_eq!(receipts[0].confirmation_code.as_ref(), Some(&code));
        let changed = submit(5);
        let code = changed.code.clone();
        royalties::set_split(&c, &release, "One", "40", None).unwrap();
        assert!(changed.confirm(&c, "owner", &sheet, &code, true).is_err());
        assert_eq!(history(&c, "owner", &label, &release).unwrap().len(), 1);
    }
    #[test]
    fn agreement_is_exact_immutable_scoped_and_audited() {
        let c = Catalogue::open_in_memory("fixture").unwrap();
        let label = c.ensure_label("A").unwrap();
        let other = c.ensure_label("B").unwrap();
        let release = c
            .create_release(&label, "036000291452", "Song", "single")
            .unwrap();
        for l in [&label, &other] {
            c.conn()
                .execute("INSERT INTO contract_owners VALUES (?, 'owner')", [l])
                .unwrap();
        }
        let set = |name, rate| royalties::set_split(&c, &release, name, rate, None).unwrap();
        set("One", "33.3333");
        set("Two", "66.6666");
        let read = || current(&c, "owner", &label, &release).unwrap();
        let sheet = read();
        assert_eq!(sheet.remainder, 1);
        let id = &sheet.shares[0].payee_id;
        let accept = || sign(&c, "owner", &sheet, id, "Two", true);
        assert!(current(&c, "owner", &other, &release).is_err());
        assert!(history(&c, "owner", &other, &release).is_err());
        assert!(sign(&c, "owner", &sheet, id, "One", true).is_err());
        assert!(sign(&c, "owner", &sheet, id, "Two", false).is_err());
        assert!(sign(&c, "another", &sheet, id, "Two", true).is_err());
        c.conn().execute_batch("CREATE TRIGGER reject_log BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(accept().is_err());
        c.conn().execute_batch("DROP TRIGGER reject_log").unwrap();
        let before = c.change_count().unwrap();
        accept().unwrap();
        assert!(accept().is_err());
        assert_eq!(before + 1, c.change_count().unwrap());
        assert_eq!(sheet.shares, read().shares);
        assert!(
            c.conn()
                .execute("UPDATE split_signatures SET declared_name='x'", [])
                .is_err()
        );
        assert!(
            c.conn()
                .execute("DELETE FROM split_signatures", [])
                .is_err()
        );
        set("One", "10");
        let second = &sheet.shares[1].payee_id;
        assert!(sign(&c, "owner", &sheet, second, "One", true).is_err());
        set("One", "33.3333");
        assert!(sign(&c, "owner", &sheet, second, "One", true).is_err());
        let receipts = history(&c, "owner", &label, &release).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].digest, sheet.digest().unwrap());
        assert_ne!(receipts[0].digest, read().digest().unwrap());
        let fresh = read();
        c.conn().execute("DELETE FROM contract_owners", []).unwrap();
        assert!(sign(&c, "owner", &fresh, second, "One", true).is_err());
    }
}
