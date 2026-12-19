use super::*;
use crate::{contracts::*, promote::*, uploads::*};
use labelkit_core::{contracts::Input, royalties::ReportMapping};
use std::io::Read;

macro_rules! actions {
    ($($category:literal { $($item:ident: $name:literal [$($field:literal),*]),* $(,)? })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub(super) enum Action { $($($item,)*)* }
        impl Action {
            pub(super) const GROUPS: &'static [(&'static str, &'static [Action])] = &[
                $(($category, &[$(Self::$item),*])),*
            ];
            pub(super) fn title(self) -> &'static str {
                match self { $($(Self::$item => $name,)*)* }
            }
            pub(super) fn fields(self) -> &'static [&'static str] {
                match self { $($(Self::$item => &[$($field),*],)*)* }
            }
        }
    };
}

actions! {
    "Account" {
        Session: "Check session" [], Send: "Send sign-in code" ["Email"],
        Verify: "Sign in" ["Email","Code"], Request: "Request access" ["Email","Name","Label"],
        Logout: "Sign out" [],
    }
    "Catalogue" {
        Search: "Search releases" ["Title, artist or UPC"], About: "Catalogue settings" [],
        Create: "Create release" ["Label","UPC","Title","Type"],
        Import: "Preview ERN" ["Open file"], Apply: "Import reviewed releases" [], Cancel: "Discard import" [],
    }
    "Release" {
        Detail: "Release details" [], Edit: "Edit release" ["Field","Value"],
        Dpid: "Set label DPID" ["DPID"], Track: "Add track" ["ISRC","Title","Disc"],
        Recording: "Edit recording" ["Recording ID","Field","Value"],
        Move: "Move track" ["Disc","Position","Move by (1 or -1)"], Remove: "Remove track" ["Disc","Position"],
        Credit: "Add credit" ["Recording ID (blank for release)","Name","Role"],
        Uncredit: "Remove credit" ["Credit ID"], Attach: "Check and attach" ["Recording ID (blank for release)","Open file"],
        Export: "Export test ERN" ["Recipient DPID","Save file"],
    }
    "Contracts" {
        Sheet: "Review split sheet" [], History: "Draft history" [],
        Terms: "Royalty approvals" [],
        Issued: "Check issued advances" ["Version digest","PDF digest","Payee ID"],
        ReviewTerms: "Review royalty changes" ["Version digest","PDF digest","Payee ID","Start","Issued advance entry","Payment reference","History reference","Paid","Recouped","Remaining","History through"],
        ConfirmTerms: "Approve for future statements" [], CancelTerms: "Discard review" [],
        Preview: "Preview contract" ["Template","Rate (%)","Advance","Currency","Months","Territory"],
        SaveDraft: "Save reviewed draft" [], Review: "Review for signature" ["Version digest","Declared signer name"],
        Sign: "Sign reviewed version" [], CancelSign: "Cancel signing" [],
        Pdf: "Save signed PDF" ["PDF digest","Save file"], CheckPdf: "Verify signed PDF" ["PDF digest","Open file"],
    }
    "Royalties" {
        Overview: "Royalty overview" [], Report: "Preview sales report" ["Open file","Source"],
        ImportReport: "Import sales report" ["Open file","Source","Start","End","ISRC column","UPC column","Store column","Territory column","Units column","Net column","Gross column","Fee column","Currency column","Currency","Decimal mark"],
        RemoveReport: "Remove report" ["Report ID"], Rematch: "Rematch sales" [],
        Splits: "Release splits" [], Split: "Set split" ["Payee","Percentage"], RemoveSplit: "Remove split" ["Payee ID"],
        Payee: "Add payee" ["Name"], UpdatePayee: "Update payee" ["Payee ID","Email","IBAN"],
        Ledger: "Payee ledger" ["Payee ID"], Entry: "Record advance" ["Payee ID","Release ID","Kind","Amount","Currency","Date","Note"],
        RemoveEntry: "Remove ledger entry" ["Entry ID"], Close: "Close period" ["Start","End"],
        Statement: "Statement breakdown" ["Statement ID"], StatementPdf: "Save statement PDF" ["Statement ID","Save file"],
        Prepare: "Prepare payout" ["Currency","Minimum"], Discard: "Discard payout" ["Run ID"],
        Approve: "Approve and save payout" ["Run ID","Approver","Reference","Save file"], Payment: "Save approved payments" ["Run ID","Save file"],
    }
    "Transfers" {
        Queue: "Upload queue" [], Upload: "Queue selected assets" ["Destination organisation ID","Asset IDs (comma separated)"],
        Resume: "Resume upload" ["Transfer ID"], Stop: "Cancel upload" ["Transfer ID"],
    }
    "Promote" {
        Campaign: "Render campaign" ["Master asset","Excerpt length (s)","Waveform JSON (optional)","Voice","Pre-save link"],
        Destinations: "Choose connected campaign account" [],
        SaveCampaign: "Upload and save draft" ["Organisation ID","Account ID","Format (image or video)","Caption","Scheduled time (RFC 3339)"],
        Labels: "Connected labels" [], Posts: "Posts and accounts" ["Organisation ID"],
        Connect: "Connect account" ["Organisation ID","Platform"], Media: "Upload media" ["Organisation ID","Open file","Account ID","Platform"],
        Draft: "Save post draft" ["Post ID (blank for new)","Organisation ID","Account ID","Kind","Caption","Media path","Scheduled time (RFC 3339)","Release reference"],
        Publish: "Approve reviewed post" [], CancelPost: "Cancel post" ["Post ID"],
    }
}

pub(super) struct Job {
    pub sheet: sheet::Request,
    pub action: Action,
    pub fields: Vec<String>,
    pub release: String,
    pub label: String,
    pub draft: Option<(Input, String)>,
    pub review: Option<String>,
    pub consent: bool,
    pub post: Option<(String, String)>,
    pub render: Value,
    pub paths: Vec<String>,
}

fn date(raw: &str) -> CmdResult<String> {
    let parts: Vec<_> = raw.split('-').collect();
    if let [day, month, year] = parts.as_slice() {
        let iso = format!("{year}-{month}-{day}");
        if labelkit_core::db::valid_date(&iso).is_some() {
            return Ok(iso);
        }
    }
    Err("Enter a date as DD-MM-YYYY.".into())
}

fn output(value: impl Serialize) -> CmdResult<Value> {
    serde_json::to_value(value).map_err(err)
}

impl Job {
    pub async fn execute(self, db: &std::sync::Arc<AppState>) -> CmdResult<Value> {
        use Action::*;
        let s = |i: usize| self.fields[i].clone();
        let opt = |i| Some(s(i)).filter(|v| !v.trim().is_empty());
        let num = |i| s(i).parse::<i64>().map_err(err);
        let id = self.release;
        let label = self.label;
        let owner = || match opt(0) {
            Some(recording) => ("recording".to_owned(), recording),
            None => ("release".to_owned(), id.clone()),
        };
        let edit = |i| match (s(i).as_str(), opt(i + 1)) {
            ("release_date" | "original_release_date" | "deal_start_date", Some(raw)) => {
                date(&raw).map(Some)
            }
            (_, v) => Ok(v),
        };
        match self.action {
            Session => output(auth::auth_state().await),
            Send => output(auth::auth_send_code(s(0)).await?),
            Verify => output(auth::auth_verify(s(0), s(1)).await?),
            Request => output(auth::auth_request_access(s(0), s(1), s(2)).await?),
            Logout => output(auth::auth_sign_out().await?),
            Search => output(list_releases(db, s(0)).await?),
            About => output(info(db).await?),
            Create => output(create_release(db, s(0), s(1), s(2), s(3)).await?),
            Import => {
                if self.paths.is_empty() {
                    return Err("Choose one or more ERN files.".into());
                }
                output(import_preview(db, self.paths).await?)
            }
            Apply => output(import_apply(db).await?),
            Cancel => output(import_cancel(db).await?),
            Detail => output(release_detail(db, id).await?),
            Edit => output(update_release(db, id, s(0), edit(0)?).await?),
            Dpid => output(set_label_dpid(db, label, opt(0)).await?),
            Track => output(add_track(db, id, s(0), s(1), num(2)?).await?),
            Recording => output(update_recording(db, s(0), s(1), edit(1)?).await?),
            Move => {
                let delta = num(2)?;
                if !matches!(delta, -1 | 1) {
                    return Err("Move one place up or down.".into());
                }
                output(move_track(db, id, num(0)?, num(1)?, delta).await?)
            }
            Remove => output(remove_track(db, id, num(0)?, num(1)?).await?),
            Credit => {
                let (kind, owner) = owner();
                output(add_credit(db, kind, owner, s(1), s(2)).await?)
            }
            Uncredit => output(remove_credit(db, s(0)).await?),
            Attach => {
                let (kind, owner) = owner();
                output(attach_file(db, kind, owner, s(1)).await?)
            }
            Export => output(export_ern(db, id, s(0), opt(1)).await?),
            Terms => output(serde_json::json!({
                "versions":contract_history(db,label.clone(),id.clone()).await?,
                "history":approval_history(db,label.clone(),id.clone()).await?,
                "payees":approval_payees(db,label,id).await?,
            })),
            Issued => {
                let allowed = approval_payees(db, label, id.clone()).await?;
                if !allowed.iter().any(|(payee, _)| payee == &self.fields[2]) {
                    return Err("Choose a payee from the latest approval list.".into());
                }
                output(
                    payee_entries(db, s(2))
                        .await?
                        .into_iter()
                        .filter(|e| {
                            e.kind == "advance"
                                && e.release_id.as_deref() == Some(id.as_str())
                                && e.statement_id.is_some()
                        })
                        .collect::<Vec<_>>(),
                )
            }
            ReviewTerms => {
                let document = contract_history(db, label.clone(), id.clone())
                    .await?
                    .into_iter()
                    .find(|version| {
                        version.preview.digest == s(0)
                            && version
                                .signatures
                                .last()
                                .is_some_and(|sig| sig.pdf_digest == s(1))
                    })
                    .ok_or("Signature history changed. Reopen this release.")?;
                let evidence = if self.fields[4..].iter().all(String::is_empty) {
                    None
                } else {
                    Some(labelkit_core::contracts::approval::Evidence {
                        entry: s(4),
                        payment_ref: s(5),
                        history_ref: s(6),
                        paid: s(7),
                        recouped: s(8),
                        remaining: s(9),
                        through: date(&s(10))?,
                    })
                };
                let review =
                    approval_review(db, label, id, s(0), s(2), date(&s(3))?, evidence).await?;
                let token = review[0].as_str().ok_or("Missing approval token.")?;
                if review[1]["pdf"] != s(1) || review[1]["digest"] != s(0) {
                    approval_cancel(db, token.into())?;
                    return Err("Signature history changed. Reopen this release.".into());
                }
                output(
                    serde_json::json!({"token":token,"terms":review[1],"signed_document":document}),
                )
            }
            ConfirmTerms => output(
                approval_confirm(
                    db,
                    self.review.ok_or("Review signed terms first.")?,
                    self.consent,
                )
                .await?,
            ),
            CancelTerms => output(approval_cancel(
                db,
                self.review.ok_or("No pending terms.")?,
            )?),
            Sheet => {
                use sheet::Request::*;
                match self.sheet {
                    View => wifi::sheet_view(db, label, id).await,
                    Open {
                        payee,
                        digest,
                        address,
                        ..
                    } => wifi::sheet_open(db.clone(), label, id, payee, digest, address).await,
                    Ping(invite) => wifi::sheet_ping(db.clone(), invite).await,
                    Close(invite) => output(wifi::sheet_close(&db.invitations, invite)),
                    Confirm {
                        invite,
                        digest,
                        code,
                    } => output(
                        wifi::sheet_confirm(db.clone(), invite, digest, code, self.consent).await?,
                    ),
                }
            }
            History => output(contract_history(db, label, id).await?),
            Preview => output(
                contract_preview(
                    db,
                    label,
                    id,
                    Input {
                        template: s(0),
                        rate: s(1),
                        advance: s(2),
                        currency: s(3),
                        term_months: s(4).parse().map_err(err)?,
                        territory: s(5),
                    },
                )
                .await?,
            ),
            SaveDraft => {
                let (input, digest) = self.draft.ok_or("Preview the draft first.")?;
                output(contract_save(db, label, id, input, digest).await?)
            }
            Review => contract_review(db, label, id, s(0), s(1)).await,
            Sign => output(
                contract_sign(
                    db,
                    self.review.ok_or("Review the version first.")?,
                    self.consent,
                )
                .await?,
            ),
            CancelSign => output(contract_cancel(
                db,
                self.review.ok_or("No pending review.")?,
            )?),
            Pdf => output(contract_export(s(1).into(), db, label, id, s(0)).await?),
            CheckPdf => {
                const MAX: u64 = 32 * 1024 * 1024;
                let mut bytes = Vec::new();
                std::fs::File::open(s(1))
                    .map_err(err)?
                    .take(MAX + 1)
                    .read_to_end(&mut bytes)
                    .map_err(err)?;
                if bytes.len() as u64 > MAX {
                    return Err("Choose a PDF up to 32 MiB.".into());
                }
                let valid = contract_verify(db, label, id, s(0), bytes).await?;
                output(if valid {
                    "PDF matches the recorded export."
                } else {
                    "PDF does not match."
                })
            }
            Overview => output(royalty_overview(db).await?),
            Report => output(report_preview(db, s(0), s(1)).await?),
            ImportReport => output(
                report_import(
                    db,
                    s(0),
                    s(1),
                    date(&s(2))?,
                    date(&s(3))?,
                    ReportMapping {
                        isrc: opt(4),
                        upc: opt(5),
                        store: opt(6),
                        territory: opt(7),
                        units: opt(8),
                        net: s(9),
                        gross: opt(10),
                        fee_percent: opt(11),
                        currency_column: opt(12),
                        currency: opt(13),
                        decimal: s(14).parse().map_err(err)?,
                    },
                )
                .await?,
            ),
            RemoveReport => output(report_remove(db, s(0)).await?),
            Rematch => output(sales_rematch(db).await?),
            Splits => output(splits(db, id).await?),
            Split => output(split_set(db, id, s(0), s(1)).await?),
            RemoveSplit => output(split_remove(db, id, s(0)).await?),
            Payee => output(payee_add(db, s(0)).await?),
            UpdatePayee => output(payee_update(db, s(0), opt(1), opt(2)).await?),
            Ledger => output(payee_entries(db, s(0)).await?),
            Entry => {
                output(entry_add(db, s(0), opt(1), s(2), s(3), s(4), date(&s(5))?, opt(6)).await?)
            }
            RemoveEntry => output(entry_remove(db, s(0)).await?),
            Close => output(period_close(db, date(&s(0))?, date(&s(1))?).await?),
            Statement => output(statement_breakdown(db, s(0)).await?),
            StatementPdf => output(statement_save_pdf(db, s(0), s(1)).await?),
            Prepare => output(payout_prepare(db, s(0), s(1)).await?),
            Discard => output(payout_discard(db, s(0)).await?),
            Approve => output(payout_approve(db, s(0), s(1), s(2), s(3)).await?),
            Payment => output(payout_export(db, s(0), s(1)).await?),
            Queue => output(upload_list(db).await?),
            Upload => output(
                upload_release(
                    db,
                    id,
                    s(0),
                    s(1).split(',').map(|v| v.trim().to_owned()).collect(),
                )
                .await?,
            ),
            Resume | Stop => {
                let transfer = s(0);
                if !upload_list(db)
                    .await?
                    .iter()
                    .any(|row| row.id == transfer && transfers::delay(&row.status).is_some())
                {
                    return Err("Choose an unfinished transfer from your queue.".into());
                }
                if self.action == Stop {
                    upload_cancel(db, transfer).await?;
                    output("Cancellation requested. Check the queue for confirmation.")
                } else {
                    output(
                        "The transfer will resume after restart until it finishes or you sign out.",
                    )
                }
            }
            Campaign => {
                campaign::render(db, id, s(0), s(2), s(1).parse().map_err(err)?, s(3), s(4)).await
            }
            Destinations => {
                let mut targets = Vec::new();
                for label in promote_labels()
                    .await?
                    .into_iter()
                    .filter(|l| self.render["label"] == l.name)
                {
                    let state = promote_state(label.org_id.clone()).await?;
                    for account in state.accounts.into_iter().filter(|a| a.connected) {
                        targets.push(serde_json::json!({"org":label.org_id,"label":label.name,"account":account}));
                    }
                }
                output(targets)
            }
            SaveCampaign => campaign::save(db, &self.render, &self.fields).await,
            Labels => output(promote_labels().await?),
            Posts => output(promote_state(s(0)).await?),
            Connect => output(promote_connect(s(0), s(1)).await?),
            Media => output(promote_upload(s(0), s(1)).await?),
            Draft => output(
                promote_save(PostDraft {
                    id: opt(0),
                    org_id: s(1),
                    account_id: s(2),
                    kind: s(3),
                    caption: s(4),
                    media_path: s(5),
                    scheduled_at: s(6),
                    release_ref: opt(7),
                })
                .await?,
            ),
            Publish => {
                let (id, updated_at) = self.post.ok_or("Review a saved post first.")?;
                output(promote_approve(id, updated_at).await?)
            }
            CancelPost => output(promote_cancel(s(0)).await?),
        }
    }
}
