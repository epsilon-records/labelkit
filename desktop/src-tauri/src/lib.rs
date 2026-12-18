//! LabelKit for desktop: a thin shell over `labelkit-core`. Every command runs against the local
//! catalogue file or uses the signed-in account for remote operations.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use labelkit_core::ern_export::{ErnContext, Snapshot, generate};
use labelkit_core::ern_import::{self, ImportPlan, ImportSummary};
use labelkit_core::model::{Asset, Label, Recording, Release, ReleaseDetail, ReleaseSummary};
use labelkit_core::{Catalogue, Owner};
use serde::Serialize;
use tauri::Manager;

mod auth;
mod contracts;
mod promote;
mod royalties_cmds;
mod uploads;
mod wifi;
use royalties_cmds::*;

pub(crate) struct AppState {
    catalogue: Mutex<Catalogue>,
    path: PathBuf,
    approval: Mutex<labelkit_core::contracts::approval::Pending>,
    signing: Mutex<labelkit_core::contracts::signing::Pending>,
    pending_import: Mutex<Option<ImportPlan>>,
}

pub(crate) type CmdResult<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) fn with<T>(
    state: &tauri::State<'_, AppState>,
    f: impl FnOnce(&Catalogue) -> labelkit_core::Result<T>,
) -> CmdResult<T> {
    let cat = state.catalogue.lock().map_err(err)?;
    f(&cat).map_err(err)
}

fn owner<'a>(kind: &str, id: &'a str) -> CmdResult<Owner<'a>> {
    match kind {
        "release" => Ok(Owner::Release(id)),
        "recording" => Ok(Owner::Recording(id)),
        _ => Err("unknown owner".into()),
    }
}

#[derive(Serialize)]
struct Info {
    path: String,
    author: String,
    labels: Vec<Label>,
    parental_warnings: Vec<&'static str>,
    recording_types: Vec<&'static str>,
    credit_roles: Vec<&'static str>,
    version: &'static str,
}

// Async, so Tauri runs it off the main thread: long checks and catalogue waits never freeze the window.
#[tauri::command]
async fn info(state: tauri::State<'_, AppState>) -> CmdResult<Info> {
    let labels = with(&state, |c| c.labels())?;
    let cat = state.catalogue.lock().map_err(err)?;
    Ok(Info {
        path: state.path.to_string_lossy().into(),
        author: cat.author().into(),
        labels,
        parental_warnings: labelkit_core::db::PARENTAL_WARNINGS.to_vec(),
        recording_types: labelkit_core::db::RECORDING_TYPES.to_vec(),
        credit_roles: labelkit_core::db::CREDIT_ROLES.to_vec(),
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[tauri::command]
async fn list_releases(
    state: tauri::State<'_, AppState>,
    query: String,
) -> CmdResult<Vec<ReleaseSummary>> {
    with(&state, |c| c.releases(&query))
}

#[tauri::command]
async fn release_detail(state: tauri::State<'_, AppState>, id: String) -> CmdResult<ReleaseDetail> {
    with(&state, |c| c.release_detail(&id))
}

#[tauri::command]
async fn update_release(
    state: tauri::State<'_, AppState>,
    id: String,
    field: String,
    value: Option<String>,
) -> CmdResult<Release> {
    with(&state, |c| c.update_release(&id, &field, value.as_deref()))
}

#[tauri::command]
async fn update_recording(
    state: tauri::State<'_, AppState>,
    id: String,
    field: String,
    value: Option<String>,
) -> CmdResult<Recording> {
    with(&state, |c| {
        c.update_recording(&id, &field, value.as_deref())
    })
}

#[tauri::command]
async fn create_release(
    state: tauri::State<'_, AppState>,
    label: String,
    upc: String,
    title: String,
    release_type: String,
) -> CmdResult<String> {
    with(&state, |c| {
        let label_id = c.ensure_label(&label)?;
        c.create_release(&label_id, &upc, &title, &release_type)
    })
}

#[tauri::command]
async fn set_label_dpid(
    state: tauri::State<'_, AppState>,
    id: String,
    dpid: Option<String>,
) -> CmdResult<()> {
    with(&state, |c| c.set_label_dpid(&id, dpid.as_deref()))
}

#[tauri::command]
async fn add_track(
    state: tauri::State<'_, AppState>,
    release_id: String,
    isrc: String,
    title: String,
    disc: i64,
) -> CmdResult<String> {
    with(&state, |c| c.add_track(&release_id, &isrc, &title, disc))
}

#[tauri::command]
async fn move_track(
    state: tauri::State<'_, AppState>,
    release_id: String,
    disc: i64,
    position: i64,
    delta: i64,
) -> CmdResult<()> {
    with(&state, |c| c.move_track(&release_id, disc, position, delta))
}

#[tauri::command]
async fn remove_track(
    state: tauri::State<'_, AppState>,
    release_id: String,
    disc: i64,
    position: i64,
) -> CmdResult<()> {
    with(&state, |c| c.remove_track(&release_id, disc, position))
}

#[tauri::command]
async fn add_credit(
    state: tauri::State<'_, AppState>,
    owner_kind: String,
    owner_id: String,
    name: String,
    role: String,
) -> CmdResult<String> {
    let o = owner(&owner_kind, &owner_id)?;
    with(&state, |c| c.add_credit(o, &name, &role, true))
}

#[tauri::command]
async fn remove_credit(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    with(&state, |c| c.remove_credit(&id))
}

/// Attach a dropped or chosen file: a WAV becomes a recording's master, a JPEG or PNG the
/// release's artwork.
#[tauri::command]
async fn attach_file(
    state: tauri::State<'_, AppState>,
    owner_kind: String,
    owner_id: String,
    path: String,
) -> CmdResult<Asset> {
    let p = Path::new(&path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let kind = match ext.as_str() {
        "wav" | "wave" => "master",
        "jpg" | "jpeg" | "png" => "artwork",
        _ => return Err("Drop a WAV master or a JPEG or PNG cover.".into()),
    };
    let o = owner(&owner_kind, &owner_id)?;
    with(&state, |c| c.attach(o, kind, p))
}

#[derive(Serialize)]
struct ImportPreview {
    releases: Vec<(String, String, String, usize)>,
    recordings: usize,
    labels: Vec<String>,
    parties: usize,
    issues: Vec<ern_import::Issue>,
    can_apply: bool,
}

const MAX_ERN_BYTES: u64 = 20 * 1024 * 1024;
/// All files of one import together.
const MAX_IMPORT_BYTES: u64 = 100 * 1024 * 1024;

/// Read ERN files into a plan and keep it until the user applies or drops it.
#[tauri::command]
async fn import_preview(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
) -> CmdResult<ImportPreview> {
    use std::io::Read as _;
    let mut docs = Vec::new();
    let mut total: u64 = 0;
    let mut total_read: u64 = 0;
    for p in &paths {
        let path = Path::new(p);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let size = std::fs::metadata(path).map_err(err)?.len();
        if size > MAX_ERN_BYTES {
            return Err(format!("{name} is larger than 20 MB."));
        }
        total += size;
        if total > MAX_IMPORT_BYTES {
            return Err("Import at most 100 MB of ERN files at a time.".into());
        }
        // Read no more than the file's limit, even if it grows while being read.
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(err)?
            .take(MAX_ERN_BYTES.min(MAX_IMPORT_BYTES - total_read) + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if bytes.len() as u64 > MAX_ERN_BYTES {
            return Err(format!("{name} is larger than 20 MB."));
        }
        // Count what was actually read: a file can grow after its size was checked.
        total_read += bytes.len() as u64;
        if total_read > MAX_IMPORT_BYTES {
            return Err("Import at most 100 MB of ERN files at a time.".into());
        }
        let text =
            String::from_utf8(bytes).map_err(|_| format!("{name} is not a UTF-8 text file."))?;
        docs.push((name, text));
    }
    let plan = ern_import::parse(&docs);
    let preview = ImportPreview {
        releases: plan
            .releases
            .values()
            .map(|r| {
                (
                    r.upc.clone(),
                    r.title.clone(),
                    r.display_artist_name.clone().unwrap_or_default(),
                    r.tracks.len(),
                )
            })
            .collect(),
        recordings: plan.recordings.len(),
        labels: plan.labels.clone(),
        parties: plan.parties.len(),
        issues: plan.issues.clone(),
        can_apply: !plan.has_errors() && !plan.releases.is_empty(),
    };
    *state.pending_import.lock().map_err(err)? = Some(plan);
    Ok(preview)
}

#[tauri::command]
async fn import_apply(state: tauri::State<'_, AppState>) -> CmdResult<ImportSummary> {
    let plan = state
        .pending_import
        .lock()
        .map_err(err)?
        .take()
        .ok_or("Nothing to import: choose the files again.")?;
    with(&state, |c| ern_import::apply(c, &plan))
}

#[tauri::command]
async fn import_cancel(state: tauri::State<'_, AppState>) -> CmdResult<()> {
    *state.pending_import.lock().map_err(err)? = None;
    Ok(())
}

#[derive(Serialize)]
struct ExportResult {
    findings: Vec<labelkit_core::ern_export::Finding>,
    path: Option<String>,
}

/// Check and write an ERN 4.3.2 test message for a release.
#[tauri::command]
async fn export_ern(
    state: tauri::State<'_, AppState>,
    release_id: String,
    recipient_dpid: String,
    path: Option<String>,
) -> CmdResult<ExportResult> {
    let cat = state.catalogue.lock().map_err(err)?;
    let snapshot = Snapshot::load(&cat, &release_id).map_err(err)?;
    let ctx = ErnContext {
        sender_dpid: snapshot.label.ddex_party_id.clone().unwrap_or_default(),
        recipient_dpid: recipient_dpid.trim().to_string(),
    };
    let export = generate(
        &snapshot,
        &ctx,
        time::OffsetDateTime::now_utc(),
        &uuid::Uuid::now_v7().to_string(),
    );
    let Some(xml) = export.xml else {
        return Ok(ExportResult {
            findings: export.findings,
            path: None,
        });
    };
    // Without a path the call only checks.
    let Some(path) = path else {
        return Ok(ExportResult {
            findings: vec![],
            path: None,
        });
    };
    std::fs::write(&path, xml).map_err(err)?;
    Ok(ExportResult {
        findings: vec![],
        path: Some(path),
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(wifi::Invitations::default())
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
            ) {
                window.state::<wifi::Invitations>().clear();
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("catalogue.db");
            let author = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "this computer".into());
            let catalogue = Catalogue::open(&path, &author)?;
            app.manage(AppState {
                catalogue: Mutex::new(catalogue),
                path,
                approval: Mutex::default(),
                signing: Mutex::default(),
                pending_import: Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            auth::auth_state,
            auth::auth_send_code,
            auth::auth_verify,
            auth::auth_sign_out,
            auth::auth_request_access,
            uploads::upload_release,
            uploads::upload_list,
            uploads::upload_step,
            uploads::upload_cancel,
            promote::promote_labels,
            promote::promote_state,
            promote::promote_connect,
            promote::promote_upload,
            promote::campaign_asset,
            promote::campaign_upload,
            promote::promote_save,
            promote::promote_approve,
            promote::promote_cancel,
            info,
            list_releases,
            release_detail,
            update_release,
            update_recording,
            create_release,
            set_label_dpid,
            add_track,
            move_track,
            remove_track,
            add_credit,
            remove_credit,
            attach_file,
            import_preview,
            import_apply,
            import_cancel,
            export_ern,
            royalty_overview,
            contracts::contract_history,
            wifi::sheet_view,
            wifi::sheet_open,
            wifi::sheet_close,
            wifi::sheet_confirm,
            wifi::sheet_ping,
            contracts::contract_preview,
            contracts::contract_save,
            contracts::approval_history,
            contracts::approval_payees,
            contracts::approval_review,
            contracts::approval_confirm,
            contracts::approval_cancel,
            contracts::contract_review,
            contracts::contract_cancel,
            contracts::contract_sign,
            contracts::contract_export,
            contracts::contract_verify,
            report_preview,
            report_import,
            report_remove,
            sales_rematch,
            splits,
            split_set,
            split_remove,
            payee_add,
            payee_update,
            payee_entries,
            entry_add,
            entry_remove,
            period_close,
            statement_breakdown,
            statement_save_pdf,
            payout_prepare,
            payout_discard,
            payout_approve,
            payout_export,
        ])
        .run(tauri::generate_context!())
        .expect("LabelKit could not start");
}
