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

// Separate from the portable catalogue and the OS login name.
fn installation(state: &AppState) -> CmdResult<String> {
    let path = state.path.with_file_name("contract-installation");
    match std::fs::File::create_new(&path) {
        Ok(mut f) => {
            let id = uuid::Uuid::now_v7().to_string();
            f.write_all(id.as_bytes()).map_err(err)?;
            Ok(id)
        }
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
        pending.0 = None;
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
    let mut pending = std::mem::take(&mut *state.signing.lock().map_err(err)?);
    auth::with_local_user(|user| {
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
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
    digest: String,
    path: String,
) -> CmdResult<()> {
    auth::with_local_user(|user| {
        let bytes = with(&state, |c| {
            signing::export(c, user, &label, &release, &digest)
        })?;
        let mut file = std::fs::File::create_new(path).map_err(err)?;
        file.write_all(&bytes).map_err(err)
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
