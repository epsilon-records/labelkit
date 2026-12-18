use crate::{AppState, CmdResult, auth, with};
use labelkit_core::contracts::{self, Input, Preview, Version};

#[tauri::command]
pub async fn contract_history(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
) -> CmdResult<Vec<Version>> {
    auth::with_local_user(|user| with(&state, |c| contracts::history(c, user, &label, &release)))
        .await
}

#[tauri::command]
pub async fn contract_preview(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    input: Input,
) -> CmdResult<Preview> {
    auth::with_local_user(|user| {
        with(&state, |c| {
            contracts::preview(c, user, &label, &release, input)
        })
    })
    .await
}

#[tauri::command]
pub async fn contract_save(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    input: Input,
    digest: String,
) -> CmdResult<Version> {
    auth::with_local_user(|user| {
        with(&state, |c| {
            contracts::save(c, user, &label, &release, input, &digest)
        })
    })
    .await
}

use crate::err;
use labelkit_core::contracts::signing::{self, Review};
use std::io::Write;
use tauri_plugin_dialog::DialogExt;

fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create_new(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

// Separate from the portable catalogue and the OS login name.
fn installation(state: &AppState) -> CmdResult<String> {
    let path = state.path.with_file_name("contract-installation");
    let id = uuid::Uuid::now_v7().to_string();
    match write_new(&path, id.as_bytes()) {
        Ok(()) => Ok(id),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let value = std::fs::read_to_string(path).map_err(err)?;
            Ok(uuid::Uuid::parse_str(&value).map_err(err)?.to_string())
        }
        Err(e) => Err(err(e)),
    }
}

#[tauri::command]
pub async fn contract_review(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    digest: String,
    name: String,
) -> CmdResult<serde_json::Value> {
    auth::with_local_user(|user| {
        let mut pending = state.signing.lock().map_err(err)?;
        let device = installation(&state)?;
        let review: Review = with(&state, |c| {
            signing::review(c, user, &label, &release, &digest, &name, &device)
        })?;
        let response = serde_json::to_value(&review).map_err(err)?;
        pending.0 = Some(review);
        Ok(response)
    })
    .await
}

#[tauri::command]
pub fn contract_cancel(state: tauri::State<'_, AppState>, token: String) -> CmdResult<()> {
    state.signing.lock().map_err(err)?.cancel(&token);
    Ok(())
}

#[tauri::command]
pub async fn contract_sign(
    state: tauri::State<'_, AppState>,
    token: String,
    consent: bool,
) -> CmdResult<Version> {
    auth::with_local_user(|user| {
        let mut pending = state.signing.lock().map_err(err)?;
        let device = installation(&state)?;
        if pending
            .0
            .as_ref()
            .is_none_or(|review| review.device != device)
        {
            return Err("Review on this installation before signing.".into());
        }
        with(&state, |c| pending.sign(c, user, &token, consent))
    })
    .await
}

#[tauri::command]
pub async fn contract_export(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    digest: String,
) -> CmdResult<Option<String>> {
    // Never accept a destination from IPC or hold the session lock across a dialog.
    let owner = auth::with_local_user(|user| {
        with(&state, |c| {
            signing::export(c, user, &label, &release, &digest)
        })?;
        Ok(user.to_owned())
    })
    .await?;
    let Some(destination) = app
        .dialog()
        .file()
        .set_file_name(format!("contract-{:.12}.pdf", digest))
        .add_filter("PDF", &["pdf"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = destination.into_path().map_err(err)?;
    auth::with_local_user(|user| {
        if user != owner {
            return Err("The owner account changed. Choose the export again.".into());
        }
        let bytes = with(&state, |c| {
            signing::export(c, user, &label, &release, &digest)
        })?;
        write_new(&path, &bytes).map_err(err)?;
        Ok(Some(path.display().to_string()))
    })
    .await
}

#[tauri::command]
pub async fn contract_verify(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    digest: String,
    file: Vec<u8>,
) -> CmdResult<bool> {
    auth::with_local_user(|user| {
        with(&state, |c| {
            signing::verify(c, user, &label, &release, &digest, &file)
        })
    })
    .await
}

use labelkit_core::contracts::approval;

#[tauri::command]
pub async fn approval_history(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
) -> CmdResult<Vec<approval::Review>> {
    auth::with_local_user(|user| with(&state, |c| approval::history(c, user, &label, &release)))
        .await
}

#[tauri::command]
pub async fn approval_review(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    digest: String,
    payee: String,
    start: String,
    evidence: Option<approval::Evidence>,
) -> CmdResult<serde_json::Value> {
    auth::with_local_user(|user| {
        let mut pending = state.approval.lock().map_err(err)?;
        with(&state, |c| {
            Ok(serde_json::to_value(pending.review_with_evidence(
                c, user, &label, &release, &digest, &payee, &start, evidence,
            )?)?)
        })
    })
    .await
}

#[tauri::command]
pub async fn approval_confirm(
    state: tauri::State<'_, AppState>,
    token: String,
    consent: bool,
) -> CmdResult<()> {
    auth::with_local_user(|user| {
        let mut pending = state.approval.lock().map_err(err)?;
        with(&state, |c| pending.approve(c, user, &token, consent))
    })
    .await
}

#[tauri::command]
pub fn approval_cancel(state: tauri::State<'_, AppState>, token: String) -> CmdResult<()> {
    state.approval.lock().map_err(err)?.cancel(&token);
    Ok(())
}

#[tauri::command]
pub async fn approval_payees(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
) -> CmdResult<Vec<(String, String)>> {
    auth::with_local_user(|user| with(&state, |c| approval::payees(c, user, &label, &release)))
        .await
}
