//! DDEX ERN 4.3.2 NewReleaseMessage export, ported from the web app's
//! `src/lib/server/ddex/ern.ts`. The checks run first; XML is written only when nothing is
//! missing. Exports are test messages until delivery through a partner is agreed.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::Result;
use crate::db::{Catalogue, Owner, PARENTAL_WARNINGS, RECORDING_TYPES};
use crate::model::{CreditRow, Label, Recording, Release, Track};

pub const ERN_NAMESPACE: &str = "http://ddex.net/xml/ern/432";
pub const ERN_AVS_VERSION: &str = "12";
pub const NOT_FOR_DELIVERY: &str = "Development export — not for delivery";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    MissingRequired,
    Unmapped,
    Ambiguous,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    /// Which record the finding is about, as the app names it.
    pub target: String,
    /// The field, for the app to jump to: `release.genre`, `recordings.<id>.isrc`.
    pub path: String,
    pub message: String,
}

/// Who the message is from and to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErnContext {
    pub sender_dpid: String,
    pub recipient_dpid: String,
}

/// A release with everything its message needs, read from the catalogue in one go.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub release: Release,
    pub label: Label,
    pub tracks: Vec<Track>,
    pub recordings: Vec<Recording>,
    pub release_credits: Vec<CreditRow>,
    pub recording_credits: Vec<(String, Vec<CreditRow>)>,
}

impl Snapshot {
    pub fn load(cat: &Catalogue, release_id: &str) -> Result<Self> {
        let release = cat.release(release_id)?;
        let label = cat.label(&release.label_id)?;
        let tracks = cat.tracks(release_id)?;
        let mut recordings: Vec<Recording> = Vec::new();
        let mut recording_credits = Vec::new();
        for t in &tracks {
            if recordings.iter().any(|r| r.id == t.recording_id) {
                continue;
            }
            recordings.push(cat.recording(&t.recording_id)?);
            recording_credits.push((
                t.recording_id.clone(),
                cat.credits(Owner::Recording(&t.recording_id))?,
            ));
        }
        Ok(Self {
            release_credits: cat.credits(Owner::Release(release_id))?,
            release,
            label,
            tracks,
            recordings,
            recording_credits,
        })
    }

    fn credits_for(&self, recording_id: &str) -> &[CreditRow] {
        self.recording_credits
            .iter()
            .find(|(id, _)| id == recording_id)
            .map(|(_, c)| c.as_slice())
            .unwrap_or(&[])
    }
}

const RELEASE_TYPES: &[(&str, &str)] = &[("single", "Single"), ("ep", "EP"), ("album", "Album")];
const CONTRIBUTORS: &[(&str, &str)] = &[
    ("remixer", "Remixer"),
    ("producer", "Producer"),
    ("composer", "Composer"),
    ("mixer", "MixingEngineer"),
    ("mastering", "MasteringEngineer"),
];

/// How each way of offering a release is written as an ERN deal: its commercial models and uses.
pub const DEALS: &[(&str, &[&str], &[&str])] = &[
    (
        "streaming",
        &["SubscriptionModel", "AdvertisementSupportedModel"],
        &["OnDemandStream", "NonInteractiveStream"],
    ),
    ("download", &["PayAsYouGoModel"], &["PermanentDownload"]),
];

fn lookup_deal(model: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    DEALS
        .iter()
        .find(|(m, _, _)| *m == model)
        .map(|(_, c, u)| (*c, *u))
}

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The ERN 4.3 LanguageAndScriptCode pattern.
pub fn is_language_code(v: &str) -> bool {
    let mut parts = v.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    // Optional script, optional region (two letters or three digits), optional variant.
    let rest: Vec<&str> = parts.collect();
    let mut i = 0;
    if i < rest.len()
        && !rest[i].is_empty()
        && rest[i].bytes().all(|c| c.is_ascii_alphabetic())
        && rest[i].len() != 2
        && rest[i].len() < 5
    {
        i += 1;
    }
    if i < rest.len()
        && ((rest[i].len() == 2 && rest[i].bytes().all(|c| c.is_ascii_alphabetic()))
            || (rest[i].len() == 3 && rest[i].bytes().all(|c| c.is_ascii_digit())))
    {
        i += 1;
    }
    if i < rest.len()
        && rest[i].len() >= 5
        && rest[i].as_bytes()[0].is_ascii_alphabetic()
        && rest[i].bytes().all(|c| c.is_ascii_alphanumeric())
    {
        i += 1;
    }
    i == rest.len()
}

/// A DDEX party ID: PADPIDA then letters and digits.
pub fn is_dpid(v: &str) -> bool {
    v.len() <= 100
        && v.strip_prefix("PADPIDA")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphanumeric()))
}

fn valid_text(v: Option<&str>) -> bool {
    v.is_some_and(|s| {
        !s.trim().is_empty()
            && s.chars().all(|c| {
                let cp = c as u32;
                cp == 9 || cp == 10 || cp == 13 || (cp >= 32 && cp != 0xfffe && cp != 0xffff)
            })
    })
}

pub fn display_title(title: &str, version: Option<&str>) -> String {
    match version {
        None => title.to_string(),
        Some(v) => {
            let suffix = format!(" ({v})");
            if title.trim_end().ends_with(&suffix) {
                title.to_string()
            } else {
                format!("{title}{suffix}")
            }
        }
    }
}

fn duration(ms: i64) -> String {
    if ms % 1000 == 0 {
        format!("PT{}S", ms / 1000)
    } else {
        format!("PT{}.{:03}S", ms / 1000, ms % 1000)
    }
}

/// Everything that stops this release from being exported. Delivery context (who it goes to)
/// is checked only when `context` is given.
pub fn findings(s: &Snapshot, context: Option<&ErnContext>) -> Vec<Finding> {
    let mut out = Vec::new();
    let release_target = format!("Release: {}", s.release.title);
    let mut add = |kind, target: &str, path: String, message: &str| {
        out.push(Finding {
            kind,
            target: target.to_string(),
            path,
            message: message.to_string(),
        })
    };
    use FindingKind::*;

    if let Some(ctx) = context {
        if !is_dpid(&ctx.sender_dpid) {
            add(
                Invalid,
                "Sender DDEX party ID",
                "context.sender_dpid".into(),
                "Enter the label's DDEX party ID (PADPIDA…).",
            );
        }
        if !is_dpid(&ctx.recipient_dpid) {
            add(
                Invalid,
                "Recipient DDEX party ID",
                "context.recipient_dpid".into(),
                "Enter the recipient's DDEX party ID (PADPIDA…).",
            );
        }
    }

    let r = &s.release;
    if s.tracks.is_empty() {
        add(
            MissingRequired,
            &release_target,
            "tracks".into(),
            "Add tracks before exporting this release.",
        );
    }
    let mut seen = std::collections::HashSet::new();
    for t in &s.tracks {
        if t.disc < 1 || t.position < 1 || !seen.insert((t.disc, t.position)) {
            add(
                Invalid,
                &release_target,
                "tracks.position".into(),
                "Disc and track positions must be positive and unique.",
            );
        }
    }
    let mut isrcs = std::collections::HashSet::new();
    for rec in &s.recordings {
        if !isrcs.insert(rec.isrc.as_str()) {
            add(
                Ambiguous,
                &release_target,
                "recordings.isrc".into(),
                "Different recordings share an ISRC.",
            );
        }
    }
    if !(12..=13).contains(&r.upc.len()) || !r.upc.bytes().all(|c| c.is_ascii_digit()) {
        add(
            Invalid,
            &release_target,
            "release.upc".into(),
            "A canonical UPC is required.",
        );
    }
    if lookup(RELEASE_TYPES, &r.release_type).is_none() {
        add(
            Unmapped,
            &release_target,
            "release.release_type".into(),
            "Compilations need separate catalogue facts before they can be exported.",
        );
    }
    if r.catalog_number.is_some() {
        add(
            Unmapped,
            &release_target,
            "release.catalog_number".into(),
            "The catalogue number needs its controlling identifier namespace; clear it to export.",
        );
    }
    if !valid_text(Some(&s.label.name)) {
        add(
            MissingRequired,
            &release_target,
            "label.name".into(),
            "The label name is required.",
        );
    }

    let check_common = |target: &str,
                        path: &str,
                        title: &str,
                        version: Option<&str>,
                        language: Option<&str>,
                        warning: Option<&str>,
                        artist: Option<&str>,
                        credits: &[CreditRow],
                        out: &mut Vec<Finding>| {
        let mut add = |kind, field: &str, message: &str| {
            out.push(Finding {
                kind,
                target: target.to_string(),
                path: format!("{path}.{field}"),
                message: message.to_string(),
            })
        };
        if !valid_text(Some(title)) {
            add(Invalid, "title", "Enter a valid title.");
        }
        if version.is_some() && !valid_text(version) {
            add(
                Invalid,
                "version_title",
                "Enter a valid version or clear it.",
            );
        }
        if (path == "release" || language.is_some()) && !language.is_some_and(is_language_code) {
            add(
                MissingRequired,
                "metadata_language",
                "Add the metadata language (such as en).",
            );
        }
        if !warning.is_some_and(|w| PARENTAL_WARNINGS.contains(&w)) {
            add(
                MissingRequired,
                "parental_warning",
                "Add the explicit-content classification.",
            );
        }
        if !valid_text(artist) {
            add(
                MissingRequired,
                "display_artist_name",
                "Add the display artist text.",
            );
        }
        if !credits.iter().any(|c| c.role == "main" && c.approved) {
            add(MissingRequired, "artists", "Add an approved main artist.");
        }
        for c in credits {
            if !c.approved {
                add(
                    Ambiguous,
                    "artists",
                    &format!("Approve {}'s credit before exporting it.", c.name),
                );
            }
        }
    };

    check_common(
        &release_target,
        "release",
        &r.title,
        r.version_title.as_deref(),
        r.metadata_language.as_deref(),
        r.parental_warning.as_deref(),
        r.display_artist_name.as_deref(),
        &s.release_credits,
        &mut out,
    );
    if !valid_text(r.genre.as_deref()) {
        out.push(Finding {
            kind: MissingRequired,
            target: release_target.clone(),
            path: "release.genre".into(),
            message: "Add the release genre.".into(),
        });
    }
    // Every optional text that is written must be valid XML text too.
    let mut texts: Vec<(String, &str, Option<&str>)> = vec![
        ("release.subgenre".into(), "subgenre", r.subgenre.as_deref()),
        (
            "release.p_line_text".into(),
            "℗ line",
            r.p_line_text.as_deref(),
        ),
        (
            "release.c_line_text".into(),
            "© line",
            r.c_line_text.as_deref(),
        ),
    ];
    for c in &s.release_credits {
        texts.push((
            "release.artists".into(),
            "artist name",
            Some(c.name.as_str()),
        ));
    }
    for (id, credits) in &s.recording_credits {
        for c in credits {
            texts.push((
                format!("recordings.{id}.artists"),
                "artist name",
                Some(c.name.as_str()),
            ));
        }
    }
    for (path, what, value) in texts {
        if value.is_some() && !valid_text(value) {
            out.push(Finding {
                kind: Invalid,
                target: release_target.clone(),
                path,
                message: format!("The {what} contains characters XML cannot hold; retype it."),
            });
        }
    }
    for (date, field, what) in [
        (r.release_date.as_deref(), "release_date", "release date"),
        (
            r.original_release_date.as_deref(),
            "original_release_date",
            "original release date",
        ),
        (
            r.deal_start_date.as_deref(),
            "deal_start_date",
            "deal start date",
        ),
    ] {
        if date.is_some_and(|d| crate::db::valid_date(d).is_none()) {
            out.push(Finding {
                kind: Invalid,
                target: release_target.clone(),
                path: format!("release.{field}"),
                message: format!("The {what} is invalid."),
            });
        }
    }
    for (value, field, message) in [
        (
            r.original_release_date.as_deref(),
            "original_release_date",
            "Add the original release date (the release date, for a first release).",
        ),
        (
            r.deal_territories.as_deref(),
            "deal_territories",
            "Add the territories the release may be sold in (Worldwide, or country codes).",
        ),
        (
            r.deal_start_date.as_deref(),
            "deal_start_date",
            "Add the date stores may start offering the release.",
        ),
        (
            r.deal_commercial_models.as_deref(),
            "deal_commercial_models",
            "Choose streaming, download, or both.",
        ),
    ] {
        if value.is_none() {
            out.push(Finding {
                kind: MissingRequired,
                target: release_target.clone(),
                path: format!("release.{field}"),
                message: message.into(),
            });
        }
    }
    if r.deal_territories
        .as_deref()
        .is_some_and(|t| crate::db::parse_territories(t).as_deref() != Some(t))
    {
        out.push(Finding {
            kind: Invalid,
            target: release_target.clone(),
            path: "release.deal_territories".into(),
            message: "Use Worldwide, or two-letter country codes such as NL BE DE.".into(),
        });
    }
    if r.deal_commercial_models
        .as_deref()
        .is_some_and(|m| crate::db::parse_commercial_models(m).as_deref() != Some(m))
    {
        out.push(Finding {
            kind: Invalid,
            target: release_target.clone(),
            path: "release.deal_commercial_models".into(),
            message: "Choose streaming, download, or both.".into(),
        });
    }
    for (year, text, which) in [
        (r.p_line_year, r.p_line_text.as_deref(), "p_line"),
        (r.c_line_year, r.c_line_text.as_deref(), "c_line"),
    ] {
        if year.is_none() || text.is_none() {
            out.push(Finding {
                kind: MissingRequired,
                target: release_target.clone(),
                path: format!("release.{which}_text"),
                message: format!(
                    "Give the {} line both a year and its text.",
                    if which == "p_line" { "℗" } else { "©" }
                ),
            });
        }
    }
    for rec in &s.recordings {
        let target = format!(
            "Recording: {}",
            display_title(&rec.title, rec.version_title.as_deref())
        );
        let path = format!("recordings.{}", rec.id);
        check_common(
            &target,
            &path,
            &rec.title,
            rec.version_title.as_deref(),
            rec.metadata_language.as_deref(),
            rec.parental_warning.as_deref(),
            rec.display_artist_name.as_deref(),
            s.credits_for(&rec.id),
            &mut out,
        );
        let mut add = |kind, field: &str, message: &str| {
            out.push(Finding {
                kind,
                target: target.clone(),
                path: format!("{path}.{field}"),
                message: message.into(),
            })
        };
        for (year, text, which, sign) in [
            (rec.p_line_year, rec.p_line_text.as_deref(), "p_line", "℗"),
            (rec.c_line_year, rec.c_line_text.as_deref(), "c_line", "©"),
        ] {
            // Recording © stays in the catalogue. It may be omitted, but never half filled.
            if which == "c_line" && year.is_none() && text.is_none() {
                continue;
            }
            if year.is_none() || text.is_none() {
                add(
                    MissingRequired,
                    &format!("{which}_text"),
                    &format!("Give the {sign} line both a year and its text."),
                );
            } else if text.is_some() && !valid_text(text) {
                add(
                    Invalid,
                    &format!("{which}_text"),
                    &format!("The {sign} line contains characters XML cannot hold; retype it."),
                );
            }
        }
        if !crate::ids::is_valid_isrc(&rec.isrc) {
            add(Invalid, "isrc", "A canonical ISRC is required.");
        }
        if !rec.duration_ms.is_some_and(|d| d > 0) {
            add(
                MissingRequired,
                "duration_ms",
                "Add the duration, or attach the master to measure it.",
            );
        }
        if !rec
            .recording_type
            .as_deref()
            .is_some_and(|t| RECORDING_TYPES.contains(&t))
        {
            add(MissingRequired, "recording_type", "Add the recording type.");
        }
        if rec.genre.is_some() || rec.subgenre.is_some() {
            add(
                Unmapped,
                "genre",
                "Track genre needs a track product with its own identifier; clear it or match the release.",
            );
        }
        for c in s.credits_for(&rec.id) {
            if !matches!(c.role.as_str(), "main" | "featured")
                && lookup(CONTRIBUTORS, &c.role).is_none()
            {
                add(Unmapped, "artists", "A credit role is not mapped to ERN.");
            }
        }
    }
    out
}

struct Xml {
    out: String,
    depth: usize,
}

fn esc(v: &str) -> String {
    let mut s = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\r' => s.push_str("&#13;"),
            _ => s.push(c),
        }
    }
    s
}

impl Xml {
    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }
    fn open(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.indent();
        let _ = write!(self.out, "<{tag}");
        for (k, v) in attrs {
            let _ = write!(self.out, " {k}=\"{}\"", esc(v));
        }
        self.out.push_str(">\n");
        self.depth += 1;
    }
    fn close(&mut self, tag: &str) {
        self.depth -= 1;
        self.indent();
        let _ = writeln!(self.out, "</{tag}>");
    }
    fn leaf(&mut self, tag: &str, text: &str) {
        self.leaf_with(tag, &[], text);
    }
    fn leaf_with(&mut self, tag: &str, attrs: &[(&str, &str)], text: &str) {
        self.indent();
        let _ = write!(self.out, "<{tag}");
        for (k, v) in attrs {
            let _ = write!(self.out, " {k}=\"{}\"", esc(v));
        }
        let _ = writeln!(self.out, ">{}</{tag}>", esc(text));
    }
}

/// The export result: either the findings that block it, or the message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Export {
    pub findings: Vec<Finding>,
    pub xml: Option<String>,
}

pub fn generate(s: &Snapshot, ctx: &ErnContext, now: OffsetDateTime, message_id: &str) -> Export {
    let findings = findings(s, Some(ctx));
    if !findings.is_empty() {
        return Export {
            findings,
            xml: None,
        };
    }
    let r = &s.release;
    let mut x = Xml {
        out: String::new(),
        depth: 0,
    };
    x.out
        .push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(x.out, "<!--{NOT_FOR_DELIVERY}-->");
    x.open(
        "ern:NewReleaseMessage",
        &[
            ("xmlns:ern", ERN_NAMESPACE),
            ("AvsVersionId", ERN_AVS_VERSION),
            (
                "LanguageAndScriptCode",
                r.metadata_language.as_deref().unwrap_or("en"),
            ),
        ],
    );
    x.open("MessageHeader", &[]);
    x.leaf("MessageId", message_id);
    x.open("MessageSender", &[]);
    x.leaf("PartyId", &ctx.sender_dpid);
    x.close("MessageSender");
    x.open("MessageRecipient", &[]);
    x.leaf("PartyId", &ctx.recipient_dpid);
    x.close("MessageRecipient");
    let created = now
        .replace_nanosecond(now.millisecond() as u32 * 1_000_000)
        .unwrap_or(now)
        .format(&Rfc3339)
        .unwrap_or_default();
    x.leaf("MessageCreatedDateTime", &created);
    x.leaf("MessageControlType", "TestMessage");
    x.close("MessageHeader");

    let label_ref = format!("Plabel{}", s.label.id);
    let mut parties: Vec<(String, String)> = vec![(label_ref.clone(), s.label.name.clone())];
    let all_credits = s
        .release_credits
        .iter()
        .chain(s.recording_credits.iter().flat_map(|(_, c)| c.iter()));
    for c in all_credits {
        let reference = format!("Pparty{}", c.party_id);
        if !parties.iter().any(|(r, _)| *r == reference) {
            parties.push((reference, c.name.clone()));
        }
    }
    parties.sort();
    x.open("PartyList", &[]);
    for (reference, name) in &parties {
        x.open("Party", &[]);
        x.leaf("PartyReference", reference);
        x.open("PartyName", &[]);
        x.leaf("FullName", name);
        x.close("PartyName");
        x.close("Party");
    }
    x.close("PartyList");

    let titles = |x: &mut Xml, title: &str, version: Option<&str>| {
        x.leaf("DisplayTitleText", &display_title(title, version));
        x.open("DisplayTitle", &[]);
        x.leaf("TitleText", title);
        if let Some(v) = version {
            x.leaf("SubTitle", v);
        }
        x.close("DisplayTitle");
    };
    let artists = |x: &mut Xml, name: &str, credits: &[CreditRow]| {
        x.leaf("DisplayArtistName", name);
        let mut order = 0;
        for c in credits
            .iter()
            .filter(|c| c.role == "main" || c.role == "featured")
        {
            order += 1;
            x.open("DisplayArtist", &[("SequenceNumber", &order.to_string())]);
            x.leaf("ArtistPartyReference", &format!("Pparty{}", c.party_id));
            x.leaf(
                "DisplayArtistRole",
                if c.role == "main" {
                    "MainArtist"
                } else {
                    "FeaturedArtist"
                },
            );
            x.close("DisplayArtist");
        }
    };

    x.open("ResourceList", &[]);
    let mut recordings = s.recordings.clone();
    recordings.sort_by(|a, b| a.id.cmp(&b.id));
    for rec in &recordings {
        let attrs: Vec<(&str, &str)> = rec
            .metadata_language
            .as_deref()
            .map(|l| vec![("LanguageAndScriptCode", l)])
            .unwrap_or_default();
        x.open("SoundRecording", &attrs);
        x.leaf("ResourceReference", &format!("A{}", rec.id));
        x.leaf("Type", rec.recording_type.as_deref().unwrap_or_default());
        x.open("SoundRecordingEdition", &[]);
        x.open("ResourceId", &[]);
        x.leaf("ISRC", &rec.isrc);
        x.close("ResourceId");
        // ERN 4.3.2 keeps a sound recording's ℗ line on its edition; it has no © line.
        if let (Some(year), Some(text)) = (rec.p_line_year, rec.p_line_text.as_deref()) {
            x.open("PLine", &[]);
            x.leaf("Year", &year.to_string());
            x.leaf("PLineText", text);
            x.close("PLine");
        }
        x.close("SoundRecordingEdition");
        titles(&mut x, &rec.title, rec.version_title.as_deref());
        let credits = s.credits_for(&rec.id);
        artists(
            &mut x,
            rec.display_artist_name.as_deref().unwrap_or_default(),
            credits,
        );
        let mut seq = 0;
        for c in credits {
            if let Some(role) = lookup(CONTRIBUTORS, &c.role) {
                seq += 1;
                x.open("Contributor", &[("SequenceNumber", &seq.to_string())]);
                x.leaf(
                    "ContributorPartyReference",
                    &format!("Pparty{}", c.party_id),
                );
                // ERN 4.3.2 wraps the role code in Value (the official XSD rejects bare text).
                x.open("Role", &[]);
                x.leaf("Value", role);
                x.close("Role");
                x.close("Contributor");
            }
        }
        x.leaf("Duration", &duration(rec.duration_ms.unwrap_or_default()));
        x.leaf(
            "ParentalWarningType",
            rec.parental_warning.as_deref().unwrap_or_default(),
        );
        // Only a declared value is exported. Not declared stays absent, never "None".
        if let Some(ai) = rec.ai_use.as_deref() {
            let v = match ai {
                "none" => "None",
                "partly" => "Partly",
                _ => "All",
            };
            x.leaf("ContainsAI", v);
        }
        x.close("SoundRecording");
    }
    x.close("ResourceList");

    x.open("ReleaseList", &[]);
    x.open("Release", &[]);
    x.leaf("ReleaseReference", &format!("R{}", r.id));
    x.leaf(
        "ReleaseType",
        lookup(RELEASE_TYPES, &r.release_type).unwrap_or_default(),
    );
    x.open("ReleaseId", &[]);
    x.leaf("ICPN", &r.upc);
    x.close("ReleaseId");
    titles(&mut x, &r.title, r.version_title.as_deref());
    artists(
        &mut x,
        r.display_artist_name.as_deref().unwrap_or_default(),
        &s.release_credits,
    );
    x.leaf("ReleaseLabelReference", &label_ref);
    if let (Some(year), Some(text)) = (r.p_line_year, r.p_line_text.as_deref()) {
        x.open("PLine", &[]);
        x.leaf("Year", &year.to_string());
        x.leaf("PLineText", text);
        x.close("PLine");
    }
    if let (Some(year), Some(text)) = (r.c_line_year, r.c_line_text.as_deref()) {
        x.open("CLine", &[]);
        x.leaf("Year", &year.to_string());
        x.leaf("CLineText", text);
        x.close("CLine");
    }
    x.open("DisplayGenre", &[]);
    x.leaf("GenreText", r.genre.as_deref().unwrap_or_default());
    if let Some(sub) = r.subgenre.as_deref() {
        x.leaf("SubGenre", sub);
    }
    x.close("DisplayGenre");
    if let Some(d) = r.release_date.as_deref() {
        x.leaf("ReleaseDate", d);
    }
    if let Some(d) = r.original_release_date.as_deref() {
        x.leaf("OriginalReleaseDate", d);
    }
    x.leaf(
        "ParentalWarningType",
        r.parental_warning.as_deref().unwrap_or_default(),
    );
    x.open("ResourceGroup", &[]);
    let mut discs: Vec<i64> = s.tracks.iter().map(|t| t.disc).collect();
    discs.sort_unstable();
    discs.dedup();
    let single = discs == [1];
    for disc in &discs {
        if !single {
            x.open("ResourceGroup", &[("ResourceGroupType", "Component")]);
        }
        x.leaf("SequenceNumber", &disc.to_string());
        let mut tracks: Vec<&Track> = s.tracks.iter().filter(|t| t.disc == *disc).collect();
        tracks.sort_by_key(|t| t.position);
        for t in tracks {
            x.open("ResourceGroupContentItem", &[]);
            x.leaf("SequenceNumber", &t.position.to_string());
            x.leaf("ReleaseResourceReference", &format!("A{}", t.recording_id));
            x.close("ResourceGroupContentItem");
        }
        if !single {
            x.close("ResourceGroup");
        }
    }
    x.close("ResourceGroup");
    x.close("Release");
    x.close("ReleaseList");
    if let (Some(territories), Some(start), Some(models)) = (
        r.deal_territories.as_deref(),
        r.deal_start_date.as_deref(),
        r.deal_commercial_models.as_deref(),
    ) {
        x.open("DealList", &[]);
        x.open("ReleaseDeal", &[]);
        x.leaf("DealReleaseReference", &format!("R{}", r.id));
        for model in models.split(' ') {
            let Some((commercial, uses)) = lookup_deal(model) else {
                continue;
            };
            x.open("Deal", &[]);
            x.open("DealTerms", &[]);
            for t in territories.split(' ') {
                x.leaf("TerritoryCode", t);
            }
            x.open("ValidityPeriod", &[]);
            x.leaf("StartDate", start);
            x.close("ValidityPeriod");
            for c in commercial {
                x.leaf("CommercialModelType", c);
            }
            for u in uses {
                x.leaf("UseType", u);
            }
            x.close("DealTerms");
            x.close("Deal");
        }
        x.close("ReleaseDeal");
        x.close("DealList");
    }
    x.close("ern:NewReleaseMessage");
    Export {
        findings: Vec::new(),
        xml: Some(x.out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_and_dpid_patterns() {
        for ok in [
            "en",
            "nl",
            "eng",
            "en-GB",
            "zh-Hans",
            "zh-Hans-CN",
            "es-419",
            "de-DE-fonipa",
        ] {
            assert!(is_language_code(ok), "{ok}");
        }
        for bad in ["", "e", "english", "en_GB", "en-", "12"] {
            assert!(!is_language_code(bad), "{bad}");
        }
        assert!(is_dpid("PADPIDA2014120301U"));
        assert!(!is_dpid("PADPIDA"));
        assert!(!is_dpid("DPID123"));
    }

    #[test]
    fn titles_and_durations() {
        assert_eq!(
            display_title("Night Drive", Some("Dub")),
            "Night Drive (Dub)"
        );
        assert_eq!(
            display_title("Night Drive (Dub)", Some("Dub")),
            "Night Drive (Dub)"
        );
        assert_eq!(duration(376_000), "PT376S");
        assert_eq!(duration(376_050), "PT376.050S");
        assert_eq!(esc("A & B <c>"), "A &amp; B &lt;c&gt;");
        assert!(!valid_text(Some("Tech\u{ffff}no")));
        assert!(!valid_text(Some("bell\u{7}")));
        assert!(valid_text(Some("Drum & Bass")));
    }
}
