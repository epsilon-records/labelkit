//! Private fake package, independent of the metadata-only ERN profile.
use crate::{
    Asset, CatalogueRelease, PartnerClient, PartnerError, PartnerRef, StorageError, Submission,
};
use postgres::Transaction;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::sync::Arc;

#[derive(Debug)]
pub enum TransferError {
    Invalid,
    Temporary,
}

/// In-process fakes only. Return immutable bytes, never a URL. Staging must
/// be idempotent by (job key, file name), invisible until submit and incapable
/// of submitting on its own. Never reopen the source object at submit.
pub trait TestStorage: PartnerClient {
    fn read(&self, key: &str) -> Result<Arc<[u8]>, TransferError>;
    fn stage(&self, job: &str, file: &str, bytes: Arc<[u8]>) -> Result<(), TransferError>;
}

#[derive(serde::Deserialize)]
pub(crate) struct Media {
    id: String,
    recording: Option<String>,
    desktop: Option<String>,
    owner: Option<String>,
    format: String,
    size: u64,
    digest: String,
}

// SQL supplies canonical UUIDs and orders both arrays by recording ID.
// A failed master join leaves null size and digest, never a shorter list.
pub(crate) fn manifest(source: &Value) -> Result<Vec<Media>, StorageError> {
    let rows = source["recordings"]
        .as_array()
        .ok_or(StorageError::Catalogue)?;
    let files: Vec<Media> =
        serde_json::from_value(source["media"].clone()).map_err(|_| StorageError::Catalogue)?;
    let mut ids = std::collections::HashSet::new();
    let mut owners = std::collections::HashSet::new();
    if files.iter().any(|file| {
        !ids.insert(&file.id) || file.owner.as_ref().is_some_and(|id| !owners.insert(id))
    }) || rows.is_empty()
        || files.len() != rows.len() + 1
        || files.iter().zip(rows).any(|(file, row)| {
            file.recording.is_none()
                || file.recording.as_deref() != row["id"].as_str()
                || file.format != "wav"
        })
        || files[rows.len()].recording.is_some()
        || !matches!(files[rows.len()].format.as_str(), "jpeg" | "png")
    {
        return Err(StorageError::Catalogue);
    }
    Ok(files)
}

pub(crate) fn assets(source: &Value) -> Result<Vec<Asset>, StorageError> {
    Ok(manifest(source)?
        .into_iter()
        .map(|file| Asset {
            file_name: format!("{}.{}", file.id, file.format),
            location: format!("sha256:{}", file.digest),
        })
        .collect())
}

pub(crate) fn current(
    tx: &mut Transaction<'_>,
    job: &Submission,
) -> Result<Vec<Media>, StorageError> {
    // Caller holds the release lock before the first read.
    // Recheck the approver's access and exact latest version under RLS.
    tx.query_opt(
        "SELECT set_config('request.jwt.claim.sub',approved_by::text,true)
        FROM delivery.versions WHERE tenant=$1::text::uuid AND release=$2::text::uuid AND version=$3",
        &[&job.tenant_id,&job.release_id,&i64::from(job.version)],
    )?.ok_or(StorageError::Catalogue)?;
    let approval = CatalogueRelease::load(tx, &job.release_id)?;
    let (version, source, _) = approval.review();
    if version != job.version || assets(source)? != job.assets {
        return Err(StorageError::Catalogue);
    }
    manifest(source)
}

// Match the desktop upload verifier. Recheck the actual bytes at handoff
// even when the row and checksum agree on a mislabeled object.
fn matches_format(format: &str, bytes: &[u8]) -> bool {
    match format {
        "wav" => {
            bytes.get(8..12) == Some(b"WAVE")
                && [b"RIFF", b"BW64", b"RF64"]
                    .iter()
                    .any(|tag| bytes.starts_with(*tag))
        }
        "jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        _ => false,
    }
}

fn digest_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to a String");
    }
    hex
}

pub(crate) fn transfer(
    storage: &impl TestStorage,
    job: &Submission,
    files: Vec<Media>,
) -> Result<(), TransferError> {
    for (file, asset) in files.into_iter().zip(&job.assets) {
        let key = match (file.desktop, file.owner, file.recording) {
            (Some(release), Some(owner), _) => format!(
                "orgs/{}/desktop/{release}/{owner}/{}",
                job.tenant_id, asset.file_name
            ),
            (None, None, Some(recording)) => format!(
                "orgs/{}/recordings/{recording}/masters/{}.wav",
                job.tenant_id, file.id
            ),
            _ => return Err(TransferError::Invalid),
        };
        let bytes = storage.read(&key)?;
        if bytes.len() as u64 != file.size
            || !matches_format(&file.format, &bytes)
            || digest_hex(&bytes) != file.digest
        {
            return Err(TransferError::Invalid);
        }
        storage.stage(&job.idempotency_key, &asset.file_name, bytes)?;
    }
    Ok(())
}

// Partner diagnostics may contain transport details. Persist only fixed
// reasons and opaque test handles. A malformed success is still uncertain.
pub(crate) fn safe_reply(
    result: Result<PartnerRef, PartnerError>,
) -> Result<PartnerRef, PartnerError> {
    match result {
        Err(PartnerError::Temporary(_)) => {
            Err(PartnerError::Temporary("temporary test failure".into()))
        }
        Err(PartnerError::Rejected(_)) => {
            Err(PartnerError::Rejected("test submission rejected".into()))
        }
        Ok(reference)
            if !reference
                .0
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                || reference.0.is_empty() =>
        {
            Err(PartnerError::Unknown(String::new()))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_recording_set_and_one_cover_required() {
        let master =
            json!({"id":"m","recording":"a","format":"wav","size":1,"digest":"a".repeat(64)});
        let cover =
            json!({"id":"c","recording":null,"format":"png","size":1,"digest":"b".repeat(64)});
        let mut source = json!({"recordings":[{"id":"a"}],"media":[master,cover]});
        assert_eq!(assets(&source).unwrap().len(), 2);
        for invalid in [
            json!([master]),
            json!([cover]),
            json!([master, master]),
            json!([master, cover, cover]),
        ] {
            source["media"] = invalid;
            assert!(assets(&source).is_err());
        }
        source["media"] = json!([master, cover]);
        source["media"][0]["recording"] = "other".into();
        assert!(assets(&source).is_err());
    }

    #[test]
    fn signatures_match_verified_upload_formats() {
        for header in [b"RIFF....WAVE", b"RF64....WAVE", b"BW64....WAVE"] {
            assert!(matches_format("wav", header));
        }
        assert!(!matches_format("wav", b"RIFF....AVI "));
        assert!(!matches_format("wav", b"WAVE"));
        assert!(matches_format("jpeg", &[255, 216, 255]));
        assert!(!matches_format("png", &[255, 216, 255]));
    }

    #[test]
    fn malformed_success_is_uncertain() {
        assert!(matches!(
            safe_reply(Ok(PartnerRef("https://invalid.example/path".into()))),
            Err(PartnerError::Unknown(_))
        ));
        let reference = PartnerRef("fake-123".into());
        assert_eq!(safe_reply(Ok(reference.clone())).unwrap(), reference);
    }
}
