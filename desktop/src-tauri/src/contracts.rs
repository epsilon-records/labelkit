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
