//! Catalogue rows as the app shows and edits them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    /// The label's own DDEX party ID (DPID), the sender on its deliveries.
    pub ddex_party_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Party {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    pub id: String,
    pub isrc: String,
    pub title: String,
    pub version_title: Option<String>,
    pub duration_ms: Option<i64>,
    pub genre: Option<String>,
    pub subgenre: Option<String>,
    /// none, partly or all. Absent means not declared, never "no AI".
    pub ai_use: Option<String>,
    pub recording_type: Option<String>,
    pub parental_warning: Option<String>,
    pub display_artist_name: Option<String>,
    pub metadata_language: Option<String>,
    /// The ℗ line: the year the recording was first published, and who owns it.
    pub p_line_year: Option<i64>,
    pub p_line_text: Option<String>,
    /// The © line. Kept in the catalogue; ERN 4.3.2 has no © line on a sound recording.
    pub c_line_year: Option<i64>,
    pub c_line_text: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub label_id: String,
    pub upc: String,
    pub catalog_number: Option<String>,
    pub title: String,
    pub version_title: Option<String>,
    /// single, ep, album or compilation.
    pub release_type: String,
    pub release_date: Option<String>,
    pub original_release_date: Option<String>,
    pub genre: Option<String>,
    pub subgenre: Option<String>,
    pub parental_warning: Option<String>,
    pub display_artist_name: Option<String>,
    pub metadata_language: Option<String>,
    pub p_line_year: Option<i64>,
    pub p_line_text: Option<String>,
    pub c_line_year: Option<i64>,
    pub c_line_text: Option<String>,
    /// Where the release may be sold: `Worldwide`, or ISO 3166 country codes separated by spaces.
    pub deal_territories: Option<String>,
    /// The first day stores may offer the release.
    pub deal_start_date: Option<String>,
    /// How stores may offer it: `streaming`, `download`, or both, separated by a space.
    pub deal_commercial_models: Option<String>,
    /// Set once the release is sent to stores; a locked release no longer takes edits.
    pub locked_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub release_id: String,
    pub recording_id: String,
    pub disc: i64,
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credit {
    pub id: String,
    pub recording_id: Option<String>,
    pub release_id: Option<String>,
    pub party_id: String,
    /// main, featured, remixer, producer, composer, mixer or mastering.
    pub role: String,
    pub position: i64,
    pub approved: bool,
}

/// A file attached to the catalogue: a recording's master or a release's artwork.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    /// recording or release.
    pub owner_kind: String,
    pub owner_id: String,
    /// master or artwork.
    pub kind: String,
    pub path: String,
    pub sha256: String,
    pub bytes: i64,
    pub report: crate::checks::CheckReport,
    /// Artwork size in pixels and the file format (JPEG, PNG, WAV), as the check read them.
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub format: Option<String>,
    pub checked_at: String,
}

/// One row of the release list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseSummary {
    pub id: String,
    pub upc: String,
    pub title: String,
    pub display_artist_name: Option<String>,
    pub label: String,
    pub release_type: String,
    pub release_date: Option<String>,
    pub catalog_number: Option<String>,
    pub tracks: i64,
    /// Things still missing before a store delivery.
    pub missing: i64,
}

/// A track as the release view lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackRow {
    pub disc: i64,
    pub position: i64,
    pub recording: Recording,
    pub artists: Vec<CreditRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditRow {
    pub id: String,
    pub party_id: String,
    pub name: String,
    pub role: String,
    pub position: i64,
    pub approved: bool,
}

/// Everything the release view needs in one call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseDetail {
    pub release: Release,
    pub label: Label,
    pub credits: Vec<CreditRow>,
    pub tracks: Vec<TrackRow>,
    pub assets: Vec<Asset>,
    pub readiness: Vec<crate::readiness::Missing>,
}
