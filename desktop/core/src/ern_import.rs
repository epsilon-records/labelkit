//! DDEX ERN 4.3 and 4.3.2 import, ported from the web app's `src/lib/server/import/ern.ts`.
//!
//! Reading builds a plan first; nothing reaches the catalogue until the plan is applied. Data
//! LabelKit cannot hold (deals, rights, territories, images) is reported by XML path, never
//! guessed at. Unlike the web importer, the desktop catalogue holds display artist text,
//! explicit-content flags, languages, recording types, ℗ and © lines and original release
//! dates, so those are imported rather than reported.

use std::collections::BTreeMap;

use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};

use crate::db::{Catalogue, Owner, new_id, now};
use crate::ids::{canonical_gtin, is_valid_isrc, normalize_isrc, party_match_key};
use crate::{Error, Result};

const NAMESPACES: [&str; 2] = [
    "http://ddex.net/xml/ern/43",
    crate::ern_export::ERN_NAMESPACE,
];
pub const MAX_ELEMENTS: usize = 20_000;
pub const MAX_DEPTH: usize = 32;
pub const MAX_FINDINGS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCredit {
    pub name: String,
    pub role: String,
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRecording {
    pub isrc: String,
    pub title: String,
    pub version_title: Option<String>,
    pub genre: Option<String>,
    pub subgenre: Option<String>,
    pub duration_ms: Option<i64>,
    pub recording_type: Option<String>,
    pub parental_warning: Option<String>,
    pub display_artist_name: Option<String>,
    pub metadata_language: Option<String>,
    pub ai_use: Option<String>,
    pub credits: Vec<PlannedCredit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTrack {
    pub disc: i64,
    pub position: i64,
    pub isrc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRelease {
    pub upc: String,
    pub label: String,
    pub release_type: String,
    pub title: String,
    pub version_title: Option<String>,
    pub genre: Option<String>,
    pub subgenre: Option<String>,
    pub catalog_number: Option<String>,
    pub release_date: Option<String>,
    pub original_release_date: Option<String>,
    pub parental_warning: Option<String>,
    pub display_artist_name: Option<String>,
    pub metadata_language: Option<String>,
    pub p_line: Option<(Option<i64>, String)>,
    pub c_line: Option<(Option<i64>, String)>,
    pub credits: Vec<PlannedCredit>,
    pub tracks: Vec<PlannedTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// error or warning.
    pub level: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportPlan {
    pub labels: Vec<String>,
    pub parties: BTreeMap<String, String>,
    pub recordings: BTreeMap<String, PlannedRecording>,
    pub releases: BTreeMap<String, PlannedRelease>,
    pub issues: Vec<Issue>,
}

impl ImportPlan {
    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.level == "error")
    }
}

struct Invalid(String);
struct TooMany;

enum Stop {
    Invalid(Invalid),
    TooMany,
}

impl From<Invalid> for Stop {
    fn from(e: Invalid) -> Self {
        Stop::Invalid(e)
    }
}
impl From<TooMany> for Stop {
    fn from(_: TooMany) -> Self {
        Stop::TooMany
    }
}

fn invalid<T>(msg: impl Into<String>) -> std::result::Result<T, Invalid> {
    Err(Invalid(msg.into()))
}

fn is_ern(n: &Node<'_, '_>) -> bool {
    n.is_element()
        && n.tag_name()
            .namespace()
            .is_none_or(|ns| NAMESPACES.contains(&ns))
}

fn children<'a, 'i>(
    n: Option<Node<'a, 'i>>,
    tag: &'a str,
) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.into_iter()
        .flat_map(|n| n.children())
        .filter(move |c| is_ern(c) && c.tag_name().name() == tag)
}

fn child<'a, 'i>(n: Option<Node<'a, 'i>>, tag: &'a str) -> Option<Node<'a, 'i>> {
    children(n, tag).next()
}

fn node_text(n: Option<Node<'_, '_>>) -> String {
    n.map(|n| {
        n.descendants()
            .filter(|d| d.is_text())
            .filter_map(|d| d.text())
            .collect::<String>()
            .trim()
            .to_string()
    })
    .unwrap_or_default()
}

fn text(n: Option<Node<'_, '_>>, tag: &str) -> String {
    node_text(child(n, tag))
}

fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn required(v: String, what: &str) -> std::result::Result<String, Invalid> {
    if v.is_empty() {
        return invalid(format!("Missing {what}."));
    }
    Ok(v)
}

fn positive(raw: &str, what: &str) -> std::result::Result<i64, Invalid> {
    match raw.parse::<i64>() {
        Ok(n)
            if raw.bytes().all(|c| c.is_ascii_digit())
                && (1..=i64::from(i32::MAX)).contains(&n) =>
        {
            Ok(n)
        }
        _ => invalid(format!("Invalid {what}.")),
    }
}

/// ISO 8601 duration, hours, minutes and seconds only, to milliseconds.
fn duration(raw: &str) -> std::result::Result<Option<i64>, Invalid> {
    if raw.is_empty() {
        return Ok(None);
    }
    let bad = || Invalid("Recording duration must use ISO hours, minutes and seconds.".into());
    let range =
        || Invalid("Recording duration must be positive and representable in milliseconds.".into());
    let mut rest = raw.strip_prefix("PT").ok_or_else(bad)?;
    let mut ms: i64 = 0;
    let mut take = |unit: char, factor: i64, rest: &mut &str| -> std::result::Result<(), Invalid> {
        if let Some(i) = rest.find(unit) {
            let (num, tail) = rest.split_at(i);
            if unit == 'S' {
                let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
                if whole.is_empty()
                    || !whole.bytes().all(|c| c.is_ascii_digit())
                    || !frac.bytes().all(|c| c.is_ascii_digit())
                {
                    return Err(bad());
                }
                if frac.len() > 3 && frac[3..].bytes().any(|c| c != b'0') {
                    return Err(Invalid(
                        "Recording duration must be positive and representable in milliseconds."
                            .into(),
                    ));
                }
                let frac3: String = frac.chars().take(3).collect::<String>();
                let frac_ms: i64 = format!("{frac3:0<3}").parse().map_err(|_| bad())?;
                let part = whole
                    .parse::<i64>()
                    .ok()
                    .and_then(|w| w.checked_mul(1000))
                    .and_then(|w| w.checked_add(frac_ms))
                    .ok_or_else(range)?;
                ms = ms.checked_add(part).ok_or_else(range)?;
            } else {
                if num.is_empty() || !num.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(bad());
                }
                let part = num
                    .parse::<i64>()
                    .ok()
                    .and_then(|n| n.checked_mul(factor))
                    .ok_or_else(range)?;
                ms = ms.checked_add(part).ok_or_else(range)?;
            }
            *rest = &tail[1..];
        }
        Ok(())
    };
    take('H', 3_600_000, &mut rest)?;
    take('M', 60_000, &mut rest)?;
    take('S', 1000, &mut rest)?;
    if !rest.is_empty() {
        return Err(bad());
    }
    if ms < 1 || ms > i64::from(i32::MAX) {
        return invalid("Recording duration must be positive and representable in milliseconds.");
    }
    Ok(Some(ms))
}

fn is_true(n: &Node<'_, '_>, attr: &str) -> bool {
    matches!(n.attribute(attr).map(str::trim), Some("true" | "1"))
}

/// The element marked as the default, else one for no single territory, else the first.
fn pick<'a, 'i>(nodes: Vec<Node<'a, 'i>>) -> Option<Node<'a, 'i>> {
    nodes
        .iter()
        .find(|n| is_true(n, "IsDefault"))
        .or_else(|| {
            nodes
                .iter()
                .find(|n| n.attribute("ApplicableTerritoryCode").is_none())
        })
        .or(nodes.first())
        .copied()
}

fn full_date(raw: &str, what: &str) -> std::result::Result<Option<String>, Invalid> {
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.starts_with('0') || crate::db::valid_date(raw).is_none() {
        return invalid(format!("{what} must be a complete calendar date."));
    }
    Ok(Some(raw.to_string()))
}

fn is_partial_date(raw: &str) -> bool {
    let b = raw.as_bytes();
    (b.len() == 4 || (b.len() == 7 && b[4] == b'-'))
        && b[0] != b'0'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_digit())
}

fn titles(n: Node<'_, '_>) -> std::result::Result<(String, Option<String>), Invalid> {
    let composite = child(Some(n), "DisplayTitle");
    let mut title = text(composite, "TitleText");
    if title.is_empty() {
        title = text(Some(n), "DisplayTitleText");
    }
    Ok((
        required(title, "display title")?,
        opt(text(composite, "SubTitle")),
    ))
}

fn genres(n: Node<'_, '_>) -> (Option<String>, Option<String>) {
    let composite = child(Some(n), "DisplayGenre").or_else(|| child(Some(n), "Genre"));
    (
        opt(text(composite, "GenreText")),
        opt(text(composite, "SubGenre")),
    )
}

fn warning(n: Node<'_, '_>) -> Option<String> {
    opt(node_text(pick(
        children(Some(n), "ParentalWarningType").collect(),
    )))
    .filter(|w| crate::db::PARENTAL_WARNINGS.contains(&w.as_str()))
}

fn language(n: Node<'_, '_>, fallback: Option<&str>) -> Option<String> {
    n.attribute("LanguageAndScriptCode")
        .or(fallback)
        .map(str::to_string)
        .filter(|l| crate::ern_export::is_language_code(l))
}

fn copyright_line(n: Node<'_, '_>, tag: &str, text_tag: &str) -> Option<(Option<i64>, String)> {
    let line = pick(children(Some(n), tag).collect())?;
    let body = opt(text(Some(line), text_tag))?;
    let year = text(Some(line), "Year")
        .parse::<i64>()
        .ok()
        .filter(|y| (1900..=2100).contains(y));
    Some((year, body))
}

fn put<T: PartialEq>(
    map: &mut BTreeMap<String, T>,
    key: &str,
    value: T,
    kind: &str,
) -> std::result::Result<(), Invalid> {
    if let Some(prev) = map.get(key)
        && *prev != value
    {
        return invalid(format!("Conflicting {kind} for {key}."));
    }
    map.insert(key.to_string(), value);
    Ok(())
}

/// Element names reported as not imported, by XML path.
fn unmapped(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["rights", "territor", "share", "deal"]
        .iter()
        .any(|w| lower.contains(w))
        || matches!(
            name,
            "CommercialModelType"
                | "UseType"
                | "ValidityPeriod"
                | "PartyId"
                | "ProprietaryId"
                | "WorkId"
                | "Image"
                | "Video"
                | "TrackRelease"
                | "LanguageOfPerformance"
        )
        || name.starts_with("Technical")
        || (name.starts_with("Name") && name.ends_with("Variant"))
}

struct Reader<'p> {
    plan: &'p mut ImportPlan,
    doc_name: String,
}

impl Reader<'_> {
    fn warn(&mut self, code: &str, message: String) -> std::result::Result<(), TooMany> {
        if self.plan.issues.len() >= MAX_FINDINGS {
            return Err(TooMany);
        }
        self.plan.issues.push(Issue {
            level: "warning".into(),
            code: code.into(),
            message: format!("{}: {message}", self.doc_name),
        });
        Ok(())
    }

    fn losses(&mut self, root: Node<'_, '_>) -> std::result::Result<(), Stop> {
        let mut pending = vec![(root, root.tag_name().name().to_string(), 1usize)];
        let mut count = 0;
        while let Some((node, path, depth)) = pending.pop() {
            count += 1;
            if count > MAX_ELEMENTS || depth > MAX_DEPTH {
                return Err(Invalid("ERN message is too complex.".into()).into());
            }
            if unmapped(node.tag_name().name()) {
                self.warn("ern.unmapped", format!("{path} was not imported."))?;
            }
            // A value scoped to some territories is imported for all of them: say so.
            if node.attribute("ApplicableTerritoryCode").is_some() {
                self.warn(
                    "ern.unmapped",
                    format!("{path}/@ApplicableTerritoryCode was not imported."),
                )?;
            }
            let items: Vec<Node<'_, '_>> = node.children().filter(Node::is_element).collect();
            for tag in [
                "DisplayTitle",
                "Genre",
                "DisplayGenre",
                "PartyName",
                "ReleaseDate",
                "ParentalWarningType",
            ] {
                if items.iter().filter(|i| i.tag_name().name() == tag).count() > 1 {
                    self.warn(
                        "ern.unmapped",
                        format!(
                            "{path}/{tag} has variants beyond the default that were not imported."
                        ),
                    )?;
                }
            }
            let mut index: BTreeMap<&str, usize> = BTreeMap::new();
            let mut next = Vec::new();
            for item in items {
                let i = index.entry(item.tag_name().name()).or_insert(0);
                *i += 1;
                next.push((
                    item,
                    format!("{path}/{}[{i}]", item.tag_name().name()),
                    depth + 1,
                ));
            }
            pending.extend(next.into_iter().rev());
        }
        Ok(())
    }

    fn read(&mut self, xml: &str) -> std::result::Result<(), Stop> {
        if !xml.trim_start().starts_with('<') {
            return Err(Invalid("Expected XML.".into()).into());
        }
        let lower = xml.to_ascii_lowercase();
        if lower.contains("<!doctype") || lower.contains("<!entity") {
            return Err(Invalid("DTD and entity declarations are not accepted.".into()).into());
        }
        let opts = ParsingOptions {
            allow_dtd: false,
            nodes_limit: (MAX_ELEMENTS * 4) as u32,
            ..ParsingOptions::default()
        };
        let doc = Document::parse_with_options(xml, opts).map_err(|e| match e {
            roxmltree::Error::NodesLimitReached => Invalid("ERN message is too complex.".into()),
            _ => Invalid("The XML could not be parsed.".into()),
        })?;
        let root = doc.root_element();
        if root.tag_name().name() != "NewReleaseMessage"
            || !root
                .tag_name()
                .namespace()
                .is_some_and(|ns| NAMESPACES.contains(&ns))
        {
            return Err(
                Invalid("Expected a DDEX ERN 4.3 or 4.3.2 NewReleaseMessage.".into()).into(),
            );
        }
        self.losses(root)?;
        let default_language = root.attribute("LanguageAndScriptCode");

        let mut party_names: BTreeMap<String, String> = BTreeMap::new();
        for p in children(child(Some(root), "PartyList"), "Party") {
            let reference = required(text(Some(p), "PartyReference"), "PartyReference")?;
            let name = required(
                text(child(Some(p), "PartyName"), "FullName"),
                "party FullName",
            )?;
            if party_names.insert(reference.clone(), name).is_some() {
                return Err(Invalid(format!("Duplicate PartyReference {reference}.")).into());
            }
        }
        let party = |reference: &str| -> std::result::Result<String, Invalid> {
            required(
                party_names.get(reference).cloned().unwrap_or_default(),
                &format!("party for reference {reference}"),
            )
        };

        let credits = |reader: &mut Self,
                       n: Node<'_, '_>,
                       artist: bool|
         -> std::result::Result<Vec<PlannedCredit>, Stop> {
            let (tag, ref_tag, role_tag) = if artist {
                ("DisplayArtist", "ArtistPartyReference", "DisplayArtistRole")
            } else {
                ("Contributor", "ContributorPartyReference", "Role")
            };
            let mut out = Vec::new();
            for (index, entry) in children(Some(n), tag).enumerate() {
                let name = party(&text(Some(entry), ref_tag))?;
                let position = match entry.attribute("SequenceNumber") {
                    Some(seq) => positive(seq, "credit sequence")? - 1,
                    None => index as i64,
                };
                for role_node in children(Some(entry), role_tag) {
                    let raw = node_text(Some(role_node));
                    let role = match raw.as_str() {
                        "MainArtist" if artist => "main",
                        "FeaturedArtist" if artist => "featured",
                        "Remixer" if !artist => "remixer",
                        "Producer" if !artist => "producer",
                        "Composer" if !artist => "composer",
                        "MixingEngineer" if !artist => "mixer",
                        "MasteringEngineer" if !artist => "mastering",
                        _ => {
                            reader.warn(
                                "ern.credit-role",
                                format!("Unsupported credit role {raw} for {name}."),
                            )?;
                            continue;
                        }
                    };
                    out.push(PlannedCredit {
                        name: name.clone(),
                        role: role.into(),
                        position,
                    });
                }
            }
            out.sort_by_key(|c| c.position);
            Ok(out)
        };

        let mut by_ref: BTreeMap<String, String> = BTreeMap::new();
        let mut credit_names: Vec<String> = Vec::new();
        for n in children(child(Some(root), "ResourceList"), "SoundRecording") {
            let reference = required(text(Some(n), "ResourceReference"), "ResourceReference")?;
            if by_ref.contains_key(&reference) {
                return Err(Invalid(format!("Duplicate ResourceReference {reference}.")).into());
            }
            let editions: Vec<_> = children(Some(n), "SoundRecordingEdition").collect();
            if editions.len() > 1 {
                return Err(Invalid(
                    "Multiple sound recording editions cannot be imported.".into(),
                )
                .into());
            }
            let mut current: Vec<String> = children(editions.first().copied(), "ResourceId")
                .filter(|id| !is_true(id, "IsReplaced"))
                .map(|id| text(Some(id), "ISRC"))
                .filter(|s| !s.is_empty())
                .map(|s| normalize_isrc(&s))
                .collect();
            current.sort();
            current.dedup();
            if current.len() != 1 || !is_valid_isrc(&current[0]) {
                return Err(Invalid(format!(
                    "Expected exactly one valid current ISRC for {reference}."
                ))
                .into());
            }
            let isrc = current.remove(0);
            let (title, version_title) = titles(n)?;
            let (genre, subgenre) = genres(n);
            let mut rec_credits = credits(self, n, true)?;
            rec_credits.extend(credits(self, n, false)?);
            credit_names.extend(rec_credits.iter().map(|c| c.name.clone()));
            let recording_type = opt(text(Some(n), "Type"))
                .filter(|t| crate::db::RECORDING_TYPES.contains(&t.as_str()));
            let ai_use = match text(Some(n), "ContainsAI").as_str() {
                "None" => Some("none".to_string()),
                "Partly" => Some("partly".to_string()),
                "All" => Some("all".to_string()),
                _ => None,
            };
            let row = PlannedRecording {
                isrc: isrc.clone(),
                title,
                version_title,
                genre,
                subgenre,
                duration_ms: duration(&text(Some(n), "Duration"))?,
                recording_type,
                parental_warning: warning(n),
                display_artist_name: opt(node_text(pick(
                    children(Some(n), "DisplayArtistName").collect(),
                ))),
                metadata_language: language(n, default_language),
                ai_use,
                credits: rec_credits,
            };
            put(&mut self.plan.recordings, &isrc, row, "recording")?;
            by_ref.insert(reference, isrc);
        }

        let releases: Vec<_> = children(child(Some(root), "ReleaseList"), "Release").collect();
        if releases.is_empty() {
            return Err(Invalid("The message contains no release.".into()).into());
        }
        let mut used_labels: Vec<String> = Vec::new();
        for n in releases {
            let id = child(Some(n), "ReleaseId");
            let upc = canonical_gtin(&text(id, "ICPN"))
                .ok_or_else(|| Invalid("A release has a missing or invalid UPC/EAN.".into()))?;
            let label_refs: Vec<String> = children(Some(n), "ReleaseLabelReference")
                .map(|r| node_text(Some(r)))
                .collect();
            let mut labels: Vec<String> = Vec::new();
            for r in &label_refs {
                let name = party(&required(r.clone(), "ReleaseLabelReference")?)?;
                if !labels.contains(&name) {
                    labels.push(name);
                }
            }
            if labels.len() != 1 {
                return Err(Invalid("A release must name one unambiguous label.".into()).into());
            }
            let label = labels.remove(0);
            used_labels.extend(label_refs);
            if !self.plan.labels.contains(&label) {
                self.plan.labels.push(label.clone());
            }
            let release_type = match text(Some(n), "ReleaseType").as_str() {
                "Single" => "single",
                "EP" => "ep",
                "Album" => "album",
                "Compilation" => "compilation",
                _ => {
                    return Err(Invalid(format!(
                        "Unsupported or missing release type for UPC/EAN {upc}."
                    ))
                    .into());
                }
            };
            let group = child(Some(n), "ResourceGroup")
                .ok_or_else(|| Invalid(format!("Missing ResourceGroup for UPC/EAN {upc}.")))?;
            let discs: Vec<_> = children(Some(group), "ResourceGroup").collect();
            if !discs.is_empty()
                && children(Some(group), "ResourceGroupContentItem")
                    .next()
                    .is_some()
            {
                return Err(Invalid(
                    "Mixed top-level and disc-level track positions are not supported.".into(),
                )
                .into());
            }
            let groups = if discs.is_empty() { vec![group] } else { discs };
            let mut tracks = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for (index, disc_node) in groups.into_iter().enumerate() {
                if children(Some(disc_node), "ResourceGroup").next().is_some() {
                    return Err(Invalid(
                        "Nested groups below the disc level are not supported.".into(),
                    )
                    .into());
                }
                let mut seq = text(Some(disc_node), "SequenceNumber");
                if seq.is_empty() {
                    seq = (index + 1).to_string();
                }
                let disc = positive(&seq, "disc position")?;
                for (i, item) in children(Some(disc_node), "ResourceGroupContentItem").enumerate() {
                    let reference = text(Some(item), "ReleaseResourceReference");
                    let isrc = by_ref.get(&reference).cloned().ok_or_else(|| {
                        Invalid(format!(
                            "Track points to an unsupported resource: {reference}."
                        ))
                    })?;
                    let mut seq = text(Some(item), "SequenceNumber");
                    if seq.is_empty() {
                        seq = (i + 1).to_string();
                    }
                    let position = positive(&seq, "track position")?;
                    if !seen.insert((disc, position)) {
                        return Err(Invalid(format!(
                            "Duplicate disc and track position {disc}:{position}."
                        ))
                        .into());
                    }
                    tracks.push(PlannedTrack {
                        disc,
                        position,
                        isrc,
                    });
                }
            }
            tracks.sort_by_key(|t| (t.disc, t.position));
            if tracks.is_empty() {
                return Err(Invalid(
                    "A release must contain at least one sound recording track.".into(),
                )
                .into());
            }
            let release_date = {
                let raw = node_text(pick(children(Some(n), "ReleaseDate").collect()));
                if is_partial_date(&raw) {
                    self.warn(
                        "ern.unmapped",
                        format!("ReleaseDate {raw} has partial precision and was not imported."),
                    )?;
                    None
                } else {
                    full_date(&raw, "ReleaseDate")?
                }
            };
            let original_release_date = {
                let raw = node_text(pick(children(Some(n), "OriginalReleaseDate").collect()));
                if is_partial_date(&raw) {
                    self.warn(
                        "ern.unmapped",
                        format!(
                            "OriginalReleaseDate {raw} has partial precision and was not imported."
                        ),
                    )?;
                    None
                } else {
                    full_date(&raw, "OriginalReleaseDate")?
                }
            };
            let (title, version_title) = titles(n)?;
            let (genre, subgenre) = genres(n);
            let release_credits = credits(self, n, true)?;
            credit_names.extend(release_credits.iter().map(|c| c.name.clone()));
            let planned = PlannedRelease {
                upc: upc.clone(),
                label,
                release_type: release_type.into(),
                title,
                version_title,
                genre,
                subgenre,
                catalog_number: opt(text(id, "CatalogNumber")),
                release_date,
                original_release_date,
                parental_warning: warning(n),
                display_artist_name: opt(node_text(pick(
                    children(Some(n), "DisplayArtistName").collect(),
                ))),
                metadata_language: language(n, default_language),
                p_line: copyright_line(n, "PLine", "PLineText"),
                c_line: copyright_line(n, "CLine", "CLineText"),
                credits: release_credits,
                tracks,
            };
            put(&mut self.plan.releases, &upc, planned, "release")?;
        }
        for (reference, name) in &party_names {
            if !used_labels.contains(reference) {
                self.plan
                    .parties
                    .entry(party_match_key(name))
                    .or_insert_with(|| name.clone());
            }
        }
        for name in credit_names {
            self.plan
                .parties
                .entry(party_match_key(&name))
                .or_insert(name);
        }
        Ok(())
    }
}

/// Read ERN messages into one plan. A document with an error adds the error and nothing else.
pub fn parse(documents: &[(String, String)]) -> ImportPlan {
    let mut plan = ImportPlan::default();
    for (name, xml) in documents {
        let mut scratch = ImportPlan {
            issues: std::mem::take(&mut plan.issues),
            ..ImportPlan::default()
        };
        // Parse into a copy so a failing document leaves the plan as it was.
        scratch.labels = plan.labels.clone();
        scratch.parties = plan.parties.clone();
        scratch.recordings = plan.recordings.clone();
        scratch.releases = plan.releases.clone();
        let result = Reader {
            plan: &mut scratch,
            doc_name: name.clone(),
        }
        .read(xml);
        match result {
            Ok(()) => plan = scratch,
            Err(Stop::TooMany) => {
                plan.issues = scratch.issues;
                plan.issues.push(Issue {
                    level: "error".into(),
                    code: "ern.too-many-findings".into(),
                    message: format!("{name}: the import has too many findings to review."),
                });
                break;
            }
            Err(Stop::Invalid(Invalid(message))) => {
                plan.issues = scratch.issues;
                plan.issues.push(Issue {
                    level: "error".into(),
                    code: "ern.invalid".into(),
                    message: format!("{name}: {message}"),
                });
                if plan.issues.len() > MAX_FINDINGS {
                    break;
                }
            }
        }
    }
    plan
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub releases_added: usize,
    pub releases_existing: usize,
    pub recordings_added: usize,
    pub recordings_existing: usize,
}

/// Write a plan into the catalogue in one transaction. Releases already in the catalogue (same
/// UPC) and recordings already in it (same ISRC) are kept as they are, never overwritten.
pub fn apply(cat: &Catalogue, plan: &ImportPlan) -> Result<ImportSummary> {
    if plan.has_errors() {
        return Err(Error::Invalid("fix the import errors first".into()));
    }
    let tx = cat.conn().unchecked_transaction()?;
    let mut summary = ImportSummary::default();
    let mut recording_ids: BTreeMap<&str, String> = BTreeMap::new();
    for (isrc, rec) in &plan.recordings {
        if let Some(existing) = cat.recording_by_isrc(isrc)? {
            summary.recordings_existing += 1;
            recording_ids.insert(isrc, existing.id);
            continue;
        }
        let id = new_id();
        tx.execute(
            "INSERT INTO recordings (id, isrc, title, version_title, duration_ms, genre, subgenre, ai_use,
               recording_type, parental_warning, display_artist_name, metadata_language, updated_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            rusqlite::params![
                id, isrc, rec.title, rec.version_title, rec.duration_ms, rec.genre, rec.subgenre, rec.ai_use,
                rec.recording_type, rec.parental_warning, rec.display_artist_name, rec.metadata_language,
                now(), cat.author()
            ],
        )?;
        cat.log("recordings", &id, "import", Some(isrc))?;
        for c in &rec.credits {
            cat.add_credit(Owner::Recording(&id), &c.name, &c.role, true)?;
        }
        summary.recordings_added += 1;
        recording_ids.insert(isrc, id);
    }
    for (upc, rel) in &plan.releases {
        if cat.release_by_upc(upc)?.is_some() {
            summary.releases_existing += 1;
            continue;
        }
        let label_id = cat.ensure_label(&rel.label)?;
        let id = new_id();
        let (p_year, p_text) = rel
            .p_line
            .clone()
            .map_or((None, None), |(y, t)| (y, Some(t)));
        let (c_year, c_text) = rel
            .c_line
            .clone()
            .map_or((None, None), |(y, t)| (y, Some(t)));
        tx.execute(
            "INSERT INTO releases (id, label_id, upc, catalog_number, title, version_title, release_type,
               release_date, original_release_date, genre, subgenre, parental_warning, display_artist_name,
               metadata_language, p_line_year, p_line_text, c_line_year, c_line_text, updated_at, author)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            rusqlite::params![
                id, label_id, upc, rel.catalog_number, rel.title, rel.version_title, rel.release_type,
                rel.release_date, rel.original_release_date, rel.genre, rel.subgenre, rel.parental_warning,
                rel.display_artist_name, rel.metadata_language, p_year, p_text, c_year, c_text,
                now(), cat.author()
            ],
        )?;
        cat.log("releases", &id, "import", Some(upc))?;
        for t in &rel.tracks {
            let rid = recording_ids
                .get(t.isrc.as_str())
                .ok_or_else(|| Error::Invalid(format!("track {} has no recording", t.isrc)))?;
            tx.execute(
                "INSERT INTO release_tracks (release_id, recording_id, disc, position) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id, rid, t.disc, t.position],
            )?;
        }
        for c in &rel.credits {
            cat.add_credit(Owner::Release(&id), &c.name, &c.role, true)?;
        }
        summary.releases_added += 1;
    }
    tx.commit()?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration("PT6M16S").ok().flatten(), Some(376_000));
        assert_eq!(duration("PT1H2M3.5S").ok().flatten(), Some(3_723_500));
        assert_eq!(duration("PT376.050S").ok().flatten(), Some(376_050));
        assert_eq!(duration("").ok().flatten(), None);
        assert!(duration("6:16").is_err());
        assert!(duration("PT0S").is_err());
        assert!(duration("PT1.0001S").is_err());
        assert!(duration("PT1.0000S").is_ok());
        assert!(duration("PT18446744073709552S").is_err());
        assert!(duration("PT9223372036854775807H").is_err());
        assert!(duration("PT2147484S").is_err());
    }

    #[test]
    fn partial_dates() {
        assert!(is_partial_date("2026"));
        assert!(is_partial_date("2026-04"));
        assert!(!is_partial_date("2026-04-01"));
        assert!(!is_partial_date("0026"));
    }

    #[test]
    fn rejects_non_ern_and_dtds() {
        let plan = parse(&[
            ("a.xml".into(), "hello".into()),
            ("b.xml".into(), "<!DOCTYPE x [<!ENTITY e 'x'>]><x/>".into()),
            (
                "c.xml".into(),
                "<NewReleaseMessage xmlns='urn:other'/>".into(),
            ),
        ]);
        let msgs: Vec<_> = plan.issues.iter().map(|i| i.message.as_str()).collect();
        assert_eq!(
            msgs,
            [
                "a.xml: Expected XML.",
                "b.xml: DTD and entity declarations are not accepted.",
                "c.xml: Expected a DDEX ERN 4.3 or 4.3.2 NewReleaseMessage."
            ]
        );
    }
}
