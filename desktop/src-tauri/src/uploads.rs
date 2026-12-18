use crate::auth::{Keychain, PUBLISHABLE_KEY, SUPABASE_URL, Store, session};
use crate::{AppState, CmdResult, with};
use labelkit_uploads::{Client, Progress, Queue, Source};
use std::path::PathBuf;

fn queue(state: &AppState) -> PathBuf {
    state.path.with_file_name("transfers.db")
}
fn account() -> CmdResult<String> {
    Keychain
        .load()
        .map(|s| s.user_id)
        .ok_or_else(|| "Sign in again.".into())
}

#[tauri::command]
pub async fn upload_release(
    state: tauri::State<'_, AppState>,
    release: String,
    org: String,
    assets: Vec<String>,
) -> CmdResult<()> {
    let user = account()?;
    let detail = with(&state, |c| c.release_detail(&release))?;
    let db = Queue::open(&queue(&state))?;
    for id in assets {
        let asset = detail
            .assets
            .iter()
            .find(|a| a.id == id)
            .ok_or("The attachment changed. Review it again.")?;
        let format = asset
            .format
            .as_deref()
            .ok_or("Check the file format first.")?;
        if !matches!(
            (asset.kind.as_str(), format),
            ("master", "WAV") | ("artwork", "JPEG" | "PNG")
        ) {
            return Err("Attach a WAV, JPEG or PNG first.".into());
        }
        db.enqueue(
            &user,
            Source {
                release: release.clone(),
                owner: asset.owner_id.clone(),
                format: format.into(),
                bytes: asset.bytes as u64,
                digest: asset.sha256.clone(),
                path: asset.path.clone(),
                title: detail.release.title.clone(),
                org: org.clone(),
                asset: id,
            },
        )?;
    }
    Ok(())
}

#[tauri::command]
pub async fn upload_list(state: tauri::State<'_, AppState>) -> CmdResult<Vec<Progress>> {
    Queue::open(&queue(&state))?.list(&account()?)
}

#[tauri::command]
pub async fn upload_cancel(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    Queue::open(&queue(&state))?.cancel(&account()?, &id)
}

#[tauri::command]
pub async fn upload_step(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    let s = session().await?;
    Client::new(SUPABASE_URL, PUBLISHABLE_KEY)?
        .step(&queue(&state), &s.user_id, &s.access_token, &id)
        .await
}
