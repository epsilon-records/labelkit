//! Royalty commands: sales reports, splits, the payee ledger, statements and payout runs.
//! Each one works on the local catalogue; payouts only write a file for the bank.

use std::io::Read as _;
use std::path::Path;

use labelkit_core::royalties::{self as r, ReportMapping};
use serde::Serialize;

use crate::{AppState, CmdResult, err, with};

const MAX_REPORT_BYTES: u64 = 50 * 1024 * 1024;

fn read_report(path: &str) -> CmdResult<(String, String)> {
    let p = Path::new(path);
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut bytes = Vec::new();
    std::fs::File::open(p)
        .map_err(err)?
        .take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return Err(format!("{name} is larger than 50 MB."));
    }
    // Reports come as UTF-8 or Windows-1252; the second keeps accented store names readable.
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => encoding_rs::WINDOWS_1252
            .decode_without_bom_handling(e.as_bytes())
            .0
            .into_owned(),
    };
    Ok((name, text))
}

#[derive(Serialize)]
pub struct Overview {
    payees: Vec<r::PayeeSummary>,
    reports: Vec<r::ReportRow>,
    statements: Vec<r::Statement>,
    payouts: Vec<r::PayoutRun>,
    recoupment_releases: Vec<String>,
}

#[tauri::command]
pub async fn royalty_overview(state: tauri::State<'_, AppState>) -> CmdResult<Overview> {
    with(&state, |c| {
        Ok(Overview {
            payees: r::payees(c)?,
            reports: r::reports(c)?,
            statements: r::statements(c, None)?,
            payouts: r::payout_runs(c)?,
            recoupment_releases: r::recoupment_releases(c)?,
        })
    })
}

#[derive(Serialize)]
pub struct Preview {
    file_name: String,
    preview: r::CsvPreview,
}

#[tauri::command]
pub async fn report_preview(
    state: tauri::State<'_, AppState>,
    path: String,
    source: String,
) -> CmdResult<Preview> {
    let (file_name, text) = read_report(&path)?;
    let preview = with(&state, |c| r::preview(c, &source, &text))?;
    Ok(Preview { file_name, preview })
}

#[tauri::command]
pub async fn report_import(
    state: tauri::State<'_, AppState>,
    path: String,
    source: String,
    period_start: String,
    period_end: String,
    mapping: ReportMapping,
) -> CmdResult<r::ReportImport> {
    let (file_name, text) = read_report(&path)?;
    with(&state, |c| {
        r::import_report(
            c,
            &source,
            &file_name,
            &text,
            &period_start,
            &period_end,
            &mapping,
        )
    })
}

#[tauri::command]
pub async fn report_remove(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    with(&state, |c| r::remove_report(c, &id))
}

#[tauri::command]
pub async fn sales_rematch(state: tauri::State<'_, AppState>) -> CmdResult<r::MatchSummary> {
    with(&state, r::rematch_summary)
}

#[tauri::command]
pub async fn splits(
    state: tauri::State<'_, AppState>,
    release_id: String,
) -> CmdResult<Vec<r::Split>> {
    with(&state, |c| r::splits(c, &release_id))
}

#[tauri::command]
pub async fn split_set(
    state: tauri::State<'_, AppState>,
    release_id: String,
    payee: String,
    percent: String,
) -> CmdResult<()> {
    with(&state, |c| {
        r::set_split(c, &release_id, &payee, &percent, None)
    })
}

#[tauri::command]
pub async fn split_remove(
    state: tauri::State<'_, AppState>,
    release_id: String,
    payee_id: String,
) -> CmdResult<()> {
    with(&state, |c| r::remove_split(c, &release_id, &payee_id))
}

#[tauri::command]
pub async fn payee_add(state: tauri::State<'_, AppState>, name: String) -> CmdResult<String> {
    with(&state, |c| r::ensure_payee(c, &name))
}

#[tauri::command]
pub async fn payee_update(
    state: tauri::State<'_, AppState>,
    id: String,
    email: Option<String>,
    iban: Option<String>,
) -> CmdResult<r::Payee> {
    with(&state, |c| {
        r::update_payee(c, &id, email.as_deref(), iban.as_deref())
    })
}

#[tauri::command]
pub async fn payee_entries(
    state: tauri::State<'_, AppState>,
    id: String,
) -> CmdResult<Vec<r::Entry>> {
    with(&state, |c| r::entries(c, &id))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn entry_add(
    state: tauri::State<'_, AppState>,
    payee_id: String,
    release_id: Option<String>,
    kind: String,
    amount: String,
    currency: String,
    on_date: String,
    note: Option<String>,
) -> CmdResult<String> {
    with(&state, |c| {
        r::add_entry(
            c,
            &payee_id,
            release_id.as_deref(),
            &kind,
            &amount,
            &currency,
            &on_date,
            note.as_deref(),
        )
    })
}

#[tauri::command]
pub async fn entry_remove(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    with(&state, |c| r::remove_entry(c, &id))
}

#[tauri::command]
pub async fn period_close(
    state: tauri::State<'_, AppState>,
    start: String,
    end: String,
) -> CmdResult<r::PeriodResult> {
    with(&state, |c| r::close_period(c, &start, &end))
}

#[tauri::command]
pub async fn statement_breakdown(
    state: tauri::State<'_, AppState>,
    id: String,
) -> CmdResult<Vec<r::ReleaseBreakdown>> {
    with(&state, |c| r::statement_breakdown(c, &id))
}

#[tauri::command]
pub async fn statement_save_pdf(
    state: tauri::State<'_, AppState>,
    id: String,
    path: String,
) -> CmdResult<()> {
    let bytes = with(&state, |c| r::statement_pdf(c, &id))?;
    std::fs::write(&path, bytes).map_err(err)
}

#[tauri::command]
pub async fn payout_prepare(
    state: tauri::State<'_, AppState>,
    currency: String,
    minimum: String,
) -> CmdResult<r::PayoutRun> {
    with(&state, |c| r::prepare_payout(c, &currency, &minimum))
}

#[tauri::command]
pub async fn payout_discard(state: tauri::State<'_, AppState>, id: String) -> CmdResult<()> {
    with(&state, |c| r::discard_payout(c, &id))
}

/// Approve a run, then write its payment file. Nothing is written before approval succeeds;
/// if writing fails afterwards, the approved run's file can be saved again with
/// `payout_export`, without booking the payments twice.
#[tauri::command]
pub async fn payout_approve(
    state: tauri::State<'_, AppState>,
    id: String,
    approver: String,
    reference: String,
    path: String,
) -> CmdResult<()> {
    let csv = with(&state, |c| r::approve_payout(c, &id, &approver, &reference))?;
    std::fs::write(Path::new(&path), csv).map_err(|e| {
        format!("The run is approved, but the payment file couldn't be saved ({e}). Save it again from the run.")
    })
}

/// Save an approved run's payment file again.
#[tauri::command]
pub async fn payout_export(
    state: tauri::State<'_, AppState>,
    id: String,
    path: String,
) -> CmdResult<()> {
    let csv = with(&state, |c| r::payment_file(c, &id))?;
    std::fs::write(Path::new(&path), csv).map_err(err)
}
