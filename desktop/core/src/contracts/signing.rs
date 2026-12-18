//! One local, single-use review per in-person signature. The catalogue is the trust root.
use super::hash;
use super::{Version, authorize, build, invalid};
use crate::{
    Catalogue, Result, db,
    pdf::{Doc, Face},
};
use rusqlite::params;
use serde::Serialize;

pub(crate) const MIGRATION: &str = r#"
CREATE TABLE contract_signatures (
    draft TEXT NOT NULL REFERENCES contract_drafts(id),
    sequence INTEGER NOT NULL,
    declared_name TEXT NOT NULL,
    account TEXT NOT NULL,
    device TEXT NOT NULL,
    signed_at TEXT NOT NULL,
    content_digest TEXT NOT NULL,
    pdf_digest TEXT NOT NULL,
    pdf BLOB NOT NULL,
    PRIMARY KEY (draft, sequence),
    UNIQUE (draft, declared_name)
) STRICT;
CREATE TRIGGER signature_append BEFORE INSERT ON contract_signatures
WHEN NEW.sequence <> (SELECT count(*)+1 FROM contract_signatures WHERE draft=NEW.draft)
 OR EXISTS (SELECT 1 FROM contract_signatures WHERE draft=NEW.draft AND declared_name=NEW.declared_name)
 OR NOT EXISTS (SELECT 1 FROM contract_drafts d JOIN contract_owners o USING(label_id)
 WHERE d.id=NEW.draft AND d.digest=NEW.content_digest AND o.user_id=NEW.account
 AND NOT EXISTS (SELECT 1 FROM contract_drafts n WHERE n.release_id=d.release_id
 AND n.label_id=d.label_id AND n.version>d.version))
BEGIN SELECT RAISE(ABORT,'Invalid signature'); END;
CREATE TRIGGER signature_no_edit BEFORE UPDATE ON contract_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;
CREATE TRIGGER signature_no_delete BEFORE DELETE ON contract_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;
"#;

#[derive(Debug, Serialize, PartialEq)]
pub struct Signature {
    pub declared_name: String,
    pub account: String,
    pub device: String,
    pub signed_at: String,
    pub content_digest: String,
    pub pdf_digest: String,
}

pub(super) fn trail(c: &Catalogue, id: &str) -> Result<Vec<Signature>> {
    let mut stmt = c.conn().prepare(
        "SELECT declared_name,account,device,signed_at,content_digest,pdf_digest
         FROM contract_signatures WHERE draft=? ORDER BY sequence",
    )?;
    Ok(stmt
        .query_map([id], |r| {
            Ok(Signature {
                declared_name: r.get(0)?,
                account: r.get(1)?,
                device: r.get(2)?,
                signed_at: r.get(3)?,
                content_digest: r.get(4)?,
                pdf_digest: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Serialize)]
pub struct Review {
    pub token: String,
    pub version: Version,
    pub declared_name: String,
    pub account: String,
    pub device: String,
    #[serde(skip)]
    label: String,
    #[serde(skip)]
    release: String,
}

pub(super) fn current(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
) -> Result<Version> {
    let version = super::versions(c, user, label, release, true)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("Save a draft first."))?;
    let p = &version.preview;
    let live = build(c, user, label, release, p.snapshot.input.clone())?;
    let bytes = serde_json::to_vec(&(&version.author, label, release, p.version, &live.snapshot))?;
    if digest != p.digest
        || hash(&bytes) != p.digest
        || serde_json::to_vec(&live.snapshot)? != serde_json::to_vec(&p.snapshot)?
    {
        return Err(invalid(
            "The draft or catalogue changed. Save and review the current version.",
        ));
    }
    Ok(version)
}

pub fn review(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
    name: &str,
    device: &str,
) -> Result<Review> {
    let _tx = c.conn().unchecked_transaction()?;
    let version = current(c, user, label, release, digest)?;
    if name.trim() != name
        || name.is_empty()
        || name.len() > 160
        || name.chars().any(char::is_control)
        || version
            .signatures
            .iter()
            .any(|s| s.declared_name.to_lowercase() == name.to_lowercase())
    {
        return Err(invalid(
            "Enter a distinct signer name of up to 160 bytes without surrounding spaces.",
        ));
    }
    let mut doc = document(&version)?;
    doc.literal(Face::Regular, 11., name)?;
    Ok(Review {
        token: db::new_id(),
        version,
        declared_name: name.into(),
        account: user.into(),
        device: device.into(),
        label: label.into(),
        release: release.into(),
    })
}

#[derive(Default)]
pub struct Pending(pub Option<Review>);

impl Pending {
    pub fn cancel(&mut self, token: &str) {
        if self.0.as_ref().is_some_and(|r| r.token == token) {
            self.0 = None;
        }
    }

    pub fn sign(
        &mut self,
        c: &Catalogue,
        user: &str,
        token: &str,
        consent: bool,
    ) -> Result<Version> {
        let stale = || invalid("Review again and explicitly consent before signing.");
        let review = self
            .0
            .take_if(|r| r.token == token && r.account == user)
            .filter(|_| consent)
            .ok_or_else(stale)?;
        let tx = c.conn().unchecked_transaction()?;
        let mut v = current(
            c,
            user,
            &review.label,
            &review.release,
            &review.version.preview.digest,
        )?;
        if v.signatures != review.version.signatures || v.id != review.version.id {
            return Err(stale());
        }
        v.signatures.push(Signature {
            declared_name: review.declared_name,
            account: user.into(),
            device: review.device,
            signed_at: db::now(),
            content_digest: v.preview.digest.clone(),
            pdf_digest: String::new(),
        });
        let pdf = document(&v)?.save();
        let sequence = v.signatures.len() as i64;
        let s = v.signatures.last_mut().expect("just appended");
        s.pdf_digest = hash(&pdf);
        tx.execute(
            "INSERT INTO contract_signatures
             (draft,sequence,declared_name,account,device,signed_at,content_digest,pdf_digest,pdf)
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![
                v.id,
                sequence,
                s.declared_name,
                user,
                s.device,
                s.signed_at,
                s.content_digest,
                s.pdf_digest,
                pdf
            ],
        )?;
        tx.execute(
            "INSERT INTO changes (at,author,table_name,row_id,op,detail)
             VALUES (?,?,'contract_signatures',?,'insert',?)",
            params![
                s.signed_at,
                user,
                format!("{}:{sequence}", v.id),
                serde_json::to_string(s)?
            ],
        )?;
        tx.commit()?;
        Ok(v)
    }
}

fn document(v: &Version) -> Result<Doc> {
    let mut doc = Doc::new("LabelKit contract", "LabelKit contract");
    let p = &v.preview;
    let snap = &p.snapshot;
    let t = &snap.input;
    doc.heading(&format!("Contract v{}", p.version), 18.);
    for line in [
        format!("Label: {}", snap.label),
        format!("Title: {}", snap.title),
        format!("UPC: {}", snap.upc),
        format!("Artist: {}", snap.artist.as_deref().unwrap_or_default()),
        format!(
            "Catalogue number: {}",
            snap.catalog_number.as_deref().unwrap_or_default()
        ),
        format!("Rate: {}%", t.rate),
        format!("Advance: {} {}", t.advance, t.currency),
        format!("Term: {} months", t.term_months),
        format!("Territory: {}", t.territory),
    ] {
        doc.literal(Face::Regular, 11., &line)?;
    }
    doc.space(14.);
    for line in &snap.lines {
        let (face, size) = match line.heading {
            0 => (Face::Regular, 11.),
            n => (Face::Bold, 18. - f32::from(n) * 2.),
        };
        doc.literal(face, size, &line.text)?;
    }
    doc.break_page();
    doc.heading("In-person signing history", 16.);
    doc.literal(
        Face::Regular,
        10.,
        "Names are self-declared. Only the owner account was authenticated.",
    )?;
    doc.literal(Face::Regular, 10., "Reviewed content SHA-256")?;
    doc.literal(Face::Mono, 10., &p.digest)?;
    for (i, s) in v.signatures.iter().enumerate() {
        doc.space(12.);
        for line in [
            format!("{}. Declared signer: {}", i + 1, s.declared_name),
            format!("Explicit consent recorded: {}", s.signed_at),
            format!("Owner account: {}", s.account),
            format!("Installation: {}", s.device),
        ] {
            doc.literal(Face::Regular, 11., &line)?;
        }
    }
    Ok(doc)
}

pub fn export(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
) -> Result<Vec<u8>> {
    let _tx = c.conn().unchecked_transaction()?;
    authorize(c, user, label, release)?;
    let bytes: Vec<u8> = c.conn().query_row(
        "SELECT s.pdf FROM contract_signatures s JOIN contract_drafts d ON s.draft=d.id
         WHERE d.label_id=? AND d.release_id=? AND s.pdf_digest=?",
        params![label, release, digest],
        |r| r.get(0),
    )?;
    if hash(&bytes) != digest {
        return Err(invalid("Stored PDF failed verification."));
    }
    Ok(bytes)
}

pub fn verify(
    c: &Catalogue,
    user: &str,
    label: &str,
    release: &str,
    digest: &str,
    file: &[u8],
) -> Result<bool> {
    if file.len() > 32 * 1024 * 1024 {
        return Err(invalid("Choose a PDF up to 32 MiB."));
    }
    let stored = export(c, user, label, release, digest)?;
    Ok(file == stored)
}
