//! Metadata-only ERN 4.3.2 TestMessage generation. Deserialize a trusted,
//! server-read snapshot (the shape of ern.ts), never client-supplied approvals.
//! Required facts are non-nullable. Unknown facts and unsupported collections
//! fail deserialization rather than silently dropping rights or deal terms.
use regex_lite::Regex;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::LazyLock;
use time::{Date, OffsetDateTime, UtcOffset, macros::format_description};

mod xml;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    org_id: String,
    release: Release,
    label: Label,
    tracks: Vec<Track>,
    recordings: Vec<Recording>,
    parties: Vec<Party>,
    credits: Vec<Credit>,
    work_links: Vec<WorkLink>,
    works: Vec<Work>,
    #[serde(rename = "writers")]
    _writers: [(); 0],
    #[serde(rename = "rights")]
    _rights: [(); 0],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Release {
    org_id: String,
    id: String,
    label_id: String,
    upc: String,
    catalog_number: Option<String>,
    #[serde(rename = "type")]
    release_type: String,
    release_date: Option<String>,
    genre: String,
    subgenre: Option<String>,
    title: String,
    version_title: Option<String>,
    metadata_language: String,
    parental_warning: String,
    display_artist_name: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Recording {
    org_id: String,
    id: String,
    isrc: String,
    duration_ms: i64,
    genre: Option<String>,
    subgenre: Option<String>,
    recording_type: String,
    ai_use: Option<String>,
    title: String,
    version_title: Option<String>,
    metadata_language: Option<String>,
    parental_warning: String,
    display_artist_name: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Label {
    org_id: String,
    id: String,
    name: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Party {
    org_id: String,
    id: String,
    display_name: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Track {
    org_id: String,
    release_id: String,
    recording_id: String,
    disc: u32,
    position: u32,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Credit {
    org_id: String,
    id: String,
    release_id: Option<String>,
    recording_id: Option<String>,
    party_id: String,
    role: String,
    position: u32,
    approved_at: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Work {
    org_id: String,
    id: String,
    iswc: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkLink {
    org_id: String,
    recording_id: String,
    composition_id: String,
}

pub struct Header<'a> {
    pub sender_dpid: &'a str,
    pub recipient_dpid: &'a str,
    pub message_id: &'a str,
    pub created: OffsetDateTime,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("Missing, invalid or unsupported ERN data in {0}")]
pub struct Invalid(pub &'static str);

static UUID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$").unwrap());
static LANGUAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-zA-Z]{2,3}(-[a-zA-Z]+)?(-[a-zA-Z]{2}|-[0-9]{3})?(-[a-zA-Z][a-zA-Z0-9]{4,})?$")
        .unwrap()
});
static ISRC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$").unwrap());

fn text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().all(|c| {
            matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
        })
}
fn warning(s: &str) -> bool {
    matches!(
        s,
        "Explicit" | "ExplicitContentEdited" | "NoAdviceAvailable" | "NotExplicit"
    )
}
fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}
const RELEASE_TYPES: &[(&str, &str)] = &[("single", "Single"), ("ep", "EP"), ("album", "Album")];
const CONTRIBUTORS: &[(&str, &str)] = &[
    ("remixer", "Remixer"),
    // AVS 12 has no generic Producer. Do not infer StudioProducer or InitialProducer.
    ("composer", "Composer"),
    ("mixer", "MixingEngineer"),
    ("mastering", "MasteringEngineer"),
];
fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}
fn is_dpid(v: &str) -> bool {
    v.len() <= 100
        && v.strip_prefix("PADPIDA")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphanumeric()))
}

impl Snapshot {
    pub(crate) fn release_id(&self) -> &str {
        &self.release.id
    }
    pub(crate) fn validate(&self, tenant: &str) -> Result<(), Invalid> {
        let r = &self.release;
        let entity = |org: &str, id: &str| org == tenant && UUID.is_match(id);
        if tenant.trim().is_empty()
            || self.org_id != tenant
            || !entity(&r.org_id, &r.id)
            || !entity(&self.label.org_id, &self.label.id)
            || self.label.id != r.label_id
            || !text(&self.label.name)
        {
            return Err(Invalid("catalogue"));
        }
        if !matches!(r.upc.len(), 12 | 13)
            || !digits(&r.upc)
            || lookup(RELEASE_TYPES, &r.release_type).is_none()
            || r.catalog_number.is_some()
            || !text(&r.genre)
            || !r.subgenre.as_deref().is_none_or(text)
            || !text(&r.title)
            || !r.version_title.as_deref().is_none_or(text)
            || !text(&r.display_artist_name)
            || !warning(&r.parental_warning)
            || !LANGUAGE.is_match(&r.metadata_language)
            || r.release_date.as_ref().is_some_and(|d| {
                d.len() != 10
                    || d.starts_with("0000")
                    || Date::parse(d, format_description!("[year]-[month]-[day]")).is_err()
            })
        {
            return Err(Invalid("release"));
        }
        let mut recordings = HashSet::new();
        let mut isrcs = HashSet::new();
        for rec in &self.recordings {
            if !entity(&rec.org_id, &rec.id)
                || !recordings.insert(&rec.id)
                || !isrcs.insert(&rec.isrc)
                || !ISRC.is_match(&rec.isrc)
                || !(1..=9_007_199_254_740_991).contains(&rec.duration_ms)
                || rec.genre.is_some()
                || rec.subgenre.is_some()
                || !matches!(
                    rec.recording_type.as_str(),
                    "MusicalWorkSoundRecording"
                        | "NonMusicalWorkSoundRecording"
                        | "SpokenWordSoundRecording"
                )
                || !matches!(
                    rec.ai_use.as_deref(),
                    None | Some("none" | "partly" | "all")
                )
                || !text(&rec.title)
                || !rec.version_title.as_deref().is_none_or(text)
                || !text(&rec.display_artist_name)
                || !warning(&rec.parental_warning)
                || rec
                    .metadata_language
                    .as_ref()
                    .is_some_and(|l| !LANGUAGE.is_match(l))
            {
                return Err(Invalid("recordings"));
            }
        }
        let mut positions = HashSet::new();
        let mut used = HashSet::new();
        for t in &self.tracks {
            if t.org_id != tenant
                || t.release_id != r.id
                || !recordings.contains(&t.recording_id)
                || t.disc == 0
                || t.position == 0
                || !positions.insert((t.disc, t.position))
            {
                return Err(Invalid("tracks"));
            }
            used.insert(&t.recording_id);
        }
        if used.is_empty() || used != recordings {
            return Err(Invalid("tracks"));
        }
        let mut parties = HashSet::new();
        for p in &self.parties {
            if !entity(&p.org_id, &p.id) || !parties.insert(&p.id) || !text(&p.display_name) {
                return Err(Invalid("parties"));
            }
        }
        let mut credits = HashSet::new();
        let mut main = HashSet::new();
        for c in &self.credits {
            if !entity(&c.org_id, &c.id)
                || !credits.insert(&c.id)
                || !parties.contains(&c.party_id)
                || OffsetDateTime::parse(
                    &c.approved_at,
                    &time::format_description::well_known::Rfc3339,
                )
                .is_err()
            {
                return Err(Invalid("credits"));
            }
            if c.role.eq_ignore_ascii_case("producer") {
                return Err(Invalid(
                    "credits.role: generic Producer is unsupported by AVS 12",
                ));
            }
            let display = matches!(c.role.as_str(), "main" | "featured");
            match (&c.release_id, &c.recording_id) {
                (Some(id), None) if *id == r.id && display => {}
                (None, Some(id))
                    if used.contains(id)
                        && (display || lookup(CONTRIBUTORS, &c.role).is_some()) => {}
                _ => return Err(Invalid("credits.target or role")),
            }
            if c.role == "main" {
                main.insert(c.recording_id.as_ref());
            }
        }
        if main.len() != used.len() + 1 {
            return Err(Invalid("credits.main"));
        }
        let mut works = HashSet::new();
        for w in &self.works {
            if !entity(&w.org_id, &w.id)
                || !works.insert(&w.id)
                || w.iswc.len() != 11
                || !w.iswc.strip_prefix('T').is_some_and(digits)
            {
                return Err(Invalid("works"));
            }
        }
        let mut links = HashSet::new();
        let mut linked = HashSet::new();
        for l in &self.work_links {
            if l.org_id != tenant
                || !used.contains(&l.recording_id)
                || !works.contains(&l.composition_id)
                || !links.insert((&l.recording_id, &l.composition_id))
            {
                return Err(Invalid("workLinks"));
            }
            linked.insert(&l.composition_id);
        }
        if linked != works {
            return Err(Invalid("workLinks"));
        }
        Ok(())
    }

    fn credits_for(&self, recording: Option<&str>) -> Vec<&Credit> {
        let mut rows: Vec<_> = self
            .credits
            .iter()
            .filter(|c| c.recording_id.as_deref() == recording)
            .collect();
        rows.sort_by_key(|c| (c.position, &c.id));
        rows
    }

    /// The tenant must come from authenticated server context.
    pub fn generate(&self, tenant: &str, header: &Header<'_>) -> Result<String, Invalid> {
        self.validate(tenant)?;
        let created = header
            .created
            .checked_to_offset(UtcOffset::UTC)
            .ok_or(Invalid("timestamp"))?;
        if !is_dpid(header.sender_dpid)
            || !is_dpid(header.recipient_dpid)
            || !text(header.message_id)
            || created.year() < 1
        {
            return Err(Invalid("header"));
        }
        let timestamp = created
            .format(format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
            ))
            .map_err(|_| Invalid("timestamp"))?;
        Ok(xml::render(self, header, &timestamp))
    }
}
