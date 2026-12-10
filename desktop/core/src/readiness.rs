//! What a release still needs before it can go to stores, in one list.

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::checks::Level;
use crate::db::{Catalogue, Owner};
use crate::ern_export::{Snapshot, findings};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Missing {
    /// error blocks delivery; warning is worth a look.
    pub level: Level,
    /// The record it is about: "Release: Night Drive", "Recording: Night Drive (Dub)".
    pub target: String,
    /// The field or file to fix, for the app to jump to.
    pub path: String,
    pub message: String,
}

/// Everything missing from one release: catalogue facts the message needs, the ℗ and © lines and
/// release date the stores ask for, and checked artwork and masters.
pub fn check(cat: &Catalogue, release_id: &str) -> Result<Vec<Missing>> {
    let snapshot = Snapshot::load(cat, release_id)?;
    let mut out: Vec<Missing> = findings(&snapshot, None)
        .into_iter()
        .map(|f| Missing {
            level: Level::Error,
            target: f.target,
            path: f.path,
            message: f.message,
        })
        .collect();
    let r = &snapshot.release;
    let target = format!("Release: {}", r.title);
    let mut need = |path: &str, message: &str| {
        if !out.iter().any(|m| m.path == path) {
            out.push(Missing {
                level: Level::Error,
                target: target.clone(),
                path: path.into(),
                message: message.into(),
            });
        }
    };
    if r.release_date.is_none() {
        need("release.release_date", "Add the release date.");
    }
    if r.p_line_text.is_none() {
        need(
            "release.p_line_text",
            "Add the ℗ line (who owns the recordings, and the year).",
        );
    }
    if r.c_line_text.is_none() {
        need(
            "release.c_line_text",
            "Add the © line (who owns the artwork and text, and the year).",
        );
    }

    match cat.asset(Owner::Release(release_id), "artwork")? {
        None => out.push(Missing {
            level: Level::Error,
            target: target.clone(),
            path: "release.artwork".into(),
            message: "Drop the cover artwork onto the release.".into(),
        }),
        Some(a) => out.extend(a.report.findings.into_iter().map(|f| Missing {
            level: f.level,
            target: target.clone(),
            path: "release.artwork".into(),
            message: f.message,
        })),
    }
    for rec in &snapshot.recordings {
        let target = format!(
            "Recording: {}",
            crate::ern_export::display_title(&rec.title, rec.version_title.as_deref())
        );
        let path = format!("recordings.{}.master", rec.id);
        match cat.asset(Owner::Recording(&rec.id), "master")? {
            None => out.push(Missing {
                level: Level::Error,
                target,
                path,
                message: "Drop the WAV master onto the track.".into(),
            }),
            Some(a) => out.extend(a.report.findings.into_iter().map(|f| Missing {
                level: f.level,
                target: target.clone(),
                path: path.clone(),
                message: f.message,
            })),
        }
    }
    // Errors first, then warnings; each group in the order found.
    out.sort_by_key(|m| m.level != Level::Error);
    Ok(out)
}

/// How many things block delivery.
pub fn blocking(list: &[Missing]) -> usize {
    list.iter().filter(|m| m.level == Level::Error).count()
}
