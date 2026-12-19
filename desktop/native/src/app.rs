use super::*;
use actions::{Action, Job};
mod controls;
use controls::*;
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};

mod actions;
mod campaign;
mod interactions;
mod profile;
#[cfg(feature = "rehearsal")]
mod rehearsal;
mod sheet;
#[cfg(all(feature = "rehearsal", not(debug_assertions)))]
compile_error!("The disposable rehearsal cannot be built for release.");
mod transfers;
mod updates;
mod workspace;

pub(crate) const PRODUCTION: bool = !cfg!(debug_assertions)
    && !cfg!(test)
    && match option_env!("LABELKIT_NATIVE_PRODUCTION") {
        Some(v) => matches!(v.as_bytes(), b"1"),
        None => false,
    }
    && option_env!("LABELKIT_NATIVE_UPDATE_PUBLIC_KEY").is_some()
    && option_env!("LABELKIT_NATIVE_CHANNEL").is_some()
    && (!cfg!(target_os = "macos") || option_env!("LABELKIT_NATIVE_TEAM").is_some());

type Reply = (Option<String>, CmdResult<Value>);

struct Screen {
    locked: bool,
    identity: Option<String>,
    revoked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sheet: sheet::Panel,
    sender: Option<Sender<Job>>,
    replies: Option<Receiver<Reply>>,
    action: Action,
    fields: Vec<Field>,
    busy: bool,
    signed_in: bool,
    account: String,
    release: String,
    label: String,
    title: String,
    result: Value,
    message: String,
    consent: bool,
    smoke: bool,
    render: Value,
    paths: Vec<String>,
    selected: usize,
    detail: Value,
    saved_stages: Vec<String>,
    stage: String,
    selection: String,
    choices: Vec<(String, String)>,
    form_id: uuid::Uuid,
    failed: bool,
}

impl Screen {
    fn new() -> Self {
        Self {
            locked: false,
            identity: None,
            revoked: Default::default(),
            sheet: Default::default(),
            sender: None,
            replies: None,
            action: Action::Session,
            fields: vec![],
            busy: false,
            signed_in: false,
            account: String::new(),
            release: String::new(),
            label: String::new(),
            title: String::new(),
            result: Value::Null,
            message: String::new(),
            consent: false,
            render: Value::Null,
            paths: vec![],
            selected: 0,
            detail: Value::Null,
            saved_stages: vec![],
            stage: String::new(),
            selection: String::new(),
            choices: Vec::new(),
            form_id: uuid::Uuid::now_v7(),
            failed: false,
            smoke: std::env::var_os("LABELKIT_NATIVE_SMOKE").is_some(),
        }
    }

    fn select(&mut self, action: Action) {
        if self.busy || !self.sheet.invite.is_empty() {
            return;
        }
        self.form_id = uuid::Uuid::now_v7();
        self.failed = false;
        self.selection.clear();
        self.choices.clear();
        self.sheet = Default::default();
        self.paths.clear();
        if !matches!(
            action,
            Action::Recording
                | Action::Move
                | Action::Remove
                | Action::Edit
                | Action::Credit
                | Action::Uncredit
                | Action::Attach
        ) {
            self.selected = 0;
        }
        self.fields = action
            .fields()
            .iter()
            .map(|name| match *name {
                "Code" | "IBAN" => Field::new(""),
                "Excerpt length (s)" => Field::new("20"),
                "Master asset" => Field::new(
                    self.detail["assets"]
                        .as_array()
                        .and_then(|a| a.iter().find(|f| f["kind"] == "master"))
                        .map(|a| string(a, "id"))
                        .unwrap_or_default(),
                ),
                "Format (image or video)" => Field::new("video"),
                "Type" if action == Action::Create => Field::new("single"),
                "Disc" => Field::new("1"),
                "Decimal mark" => Field::new("."),
                _ => Field::new(""),
            })
            .collect();
        self.action = action;
        self.result = Value::Null;
        self.message.clear();
        self.consent = false;
    }

    fn submit(&mut self, action: Action) {
        use Action::*;
        if self.busy || self.smoke || (!self.sheet.invite.is_empty() && action != Sheet) {
            return;
        }
        if !(self.signed_in
            || matches!(action, Session | Send | Verify | Request)
            || (self.locked && action == Logout))
        {
            return;
        }
        if action == ConfirmTerms
            && (!self.consent
                || self.action != ReviewTerms
                || self.result["token"].as_str().is_none())
        {
            return;
        }
        if action == Sign
            && (!self.consent || self.action != Review || self.result["token"].as_str().is_none())
        {
            return;
        }
        if (action == Apply && (self.action != Import || self.result["can_apply"] != true))
            || (action == Publish
                && (self.action != Publish
                    || self.result["status"] != "draft"
                    || ["id", "updated_at"]
                        .iter()
                        .any(|key| string(&self.result, key).is_empty())))
        {
            return;
        }
        let draft = if action == SaveDraft {
            let Ok(input) = serde_json::from_value(self.result["snapshot"]["input"].clone()) else {
                return;
            };
            Some((input, string(&self.result, "digest")))
        } else {
            None
        };
        if action
            .fields()
            .iter()
            .zip(&self.fields)
            .any(|(name, input)| *name == "Save file" && input.text.is_empty())
            && action != Export
        {
            self.failed = true;
            self.message = "Choose a destination first.".into();
            return;
        }
        let job = Job {
            sheet: self.sheet.request.clone(),
            action,
            fields: self.fields.iter().map(|v| v.text.clone()).collect(),
            release: self.release.clone(),
            label: self.label.clone(),
            draft,
            paths: self.paths.clone(),
            render: if matches!(action, SaveCampaign | Destinations) {
                self.render.clone()
            } else {
                Value::Null
            },
            post: if action == Publish && self.action == Publish && self.result["status"] == "draft"
            {
                Some((
                    string(&self.result, "id"),
                    string(&self.result, "updated_at"),
                ))
            } else {
                None
            },
            review: self.result["token"].as_str().map(str::to_owned),
            consent: self.consent,
        };
        if let Some(sender) = &self.sender {
            if sender.send(job).is_ok() {
                self.failed = false;
                self.busy = true;
                self.message.clear();
                self.action = action;
                if matches!(
                    action,
                    Sign | CancelSign
                        | ConfirmTerms
                        | CancelTerms
                        | Apply
                        | Cancel
                        | SaveDraft
                        | Publish
                ) {
                    self.fields.clear();
                    self.result = Value::Null;
                    self.consent = false;
                }
            } else {
                self.failed = true;
                self.message = "Restart LabelKit to reconnect to the catalogue.".into();
            }
        }
    }

    fn receive(&mut self, reply: CmdResult<Value>) {
        use Action::*;
        self.busy = false;
        self.failed = reply.is_err();
        if self.action == Sheet {
            self.sheet_reply(reply);
            return;
        }
        let result = match reply {
            Ok(v) => v,
            Err(e) => {
                if self.action == Verify {
                    self.fields[1] = Field::new("");
                } else if matches!(self.action, Session | Logout) {
                    self.clear_selection();
                    self.signed_in = false;
                    self.account.clear();
                    self.select(if self.locked { Logout } else { Send });
                }
                self.message = e;
                return;
            }
        };
        match self.action {
            Session | Verify => {
                // A refresh may return a different account. Never carry the previous
                // release, draft or rendered media into a newly loaded session.
                self.clear_selection();
                self.locked = result["locked"].is_string();
                self.signed_in = result["signed_in"] == true;
                self.account = string(&result, "email");
                if self.signed_in && result["offline"] == true {
                    self.account.push_str(" · Offline");
                }
                if self.signed_in {
                    self.select(Search);
                    self.submit(Search);
                } else {
                    self.select(if self.locked { Logout } else { Send });
                    if self.locked {
                        self.message = string(&result, "locked");
                    } else if result["offline"] == true {
                        self.message = "Session expired. Connect and sign in again.".into();
                    }
                }
                return;
            }
            Send => {
                let email = self.fields[0].text.clone();
                self.select(Verify);
                self.fields[0] = Field::new(email);
                return;
            }
            Logout => {
                self.locked = false;
                self.clear_selection();
                self.account.clear();
                self.signed_in = false;
                self.select(Send);
                return;
            }
            Create => {
                self.clear_selection();
                self.release = result.as_str().unwrap_or_default().into();
                self.label.clear();
                self.title.clear();
                self.select(Detail);
                self.submit(Detail);
                return;
            }
            Entry => {
                // A second advance requires choosing the payee and release again.
                self.select(Overview);
                self.submit(Overview);
                return;
            }
            Draft => {
                let org = std::mem::take(&mut self.fields[1]);
                self.select(Posts);
                self.fields[0] = org;
                self.submit(Posts);
                return;
            }
            Issued => {
                let bound = std::mem::take(&mut self.fields);
                let label = std::mem::take(&mut self.selection);
                self.select(ReviewTerms);
                self.selection = label;
                for (field, value) in self.fields.iter_mut().zip(bound) {
                    *field = value;
                }
                for entry in result.as_array().into_iter().flatten() {
                    let mut summary = String::new();
                    describe(entry, 0, &mut summary);
                    self.choices.push((
                        string(entry, "id"),
                        summary
                            .lines()
                            .map(str::trim)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    ));
                }
                return;
            }
            Media => {
                let path = result.as_str().unwrap_or_default().to_owned();
                let mut values = std::mem::take(&mut self.fields);
                let label = std::mem::take(&mut self.selection);
                self.select(Draft);
                self.selection = label;
                let image = values[1].text.to_ascii_lowercase();
                self.fields[3] =
                    Field::new(if image.ends_with(".jpg") || image.ends_with(".jpeg") {
                        "image"
                    } else if values[3].text == "instagram" {
                        "reel"
                    } else {
                        "video"
                    });
                self.fields[1] = std::mem::take(&mut values[0]);
                self.fields[2] = std::mem::take(&mut values[2]);
                self.fields[5] = Field::new(path);
                self.message = "Media uploaded. Review the draft before saving.".into();
                return;
            }
            Campaign => {
                self.render = result.clone();
                self.saved_stages.clear();
            }
            SaveCampaign => {
                self.saved_stages.push(self.stage.clone());
                self.select(Campaign);
                self.result = self.render.clone();
                self.message = "Draft saved. Approval is separate.".into();
                return;
            }
            Detail => {
                self.selected = self.selected.min(
                    result["tracks"]
                        .as_array()
                        .map_or(0, |v| v.len().saturating_sub(1)),
                );
                self.detail = result.clone();
                self.label = string(&result["release"], "label_id");
                self.title = string(&result["release"], "title");
            }
            Edit | Recording | Move | Attach | Remove | Track | Credit | Uncredit | Dpid => {
                let mut selected = self.selected;
                if self.action == Move {
                    if let [disc, position, delta] = self.fields.as_slice() {
                        if let (Ok(disc), Ok(position), Ok(delta)) = (
                            disc.text.parse::<i64>(),
                            position.text.parse::<i64>(),
                            delta.text.parse::<i64>(),
                        ) {
                            selected =
                                interactions::destination(&self.detail, disc, position, delta)
                                    .unwrap_or(selected);
                        }
                    }
                }
                self.select(Detail);
                self.selected = selected;
                self.submit(Detail);
                return;
            }
            _ => {}
        }
        self.message = if result.is_null() {
            "Saved.".into()
        } else {
            String::new()
        };
        self.result = result;
    }
}

fn string(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn submit(action: Action) -> Form {
    button(
        format!("run-{action:?}"),
        action.title(),
        true,
        move |s, _| s.submit(action),
    )
}
fn menu(s: &Screen) -> Form {
    use Action::*;
    let mut list = Form::default();
    for &(group, items) in Action::GROUPS {
        if group != "Account" && !s.signed_in {
            continue;
        }
        if matches!(group, "Release" | "Contracts") && s.label.is_empty() {
            continue;
        }
        list = list.child(item("section", group));
        for &action in items {
            if matches!(
                action,
                Sign | CancelSign
                    | ConfirmTerms
                    | CancelTerms
                    | Apply
                    | Cancel
                    | SaveDraft
                    | Publish
            ) {
                continue;
            }
            // These forms require a record chosen from the parent view.
            if matches!(
                action,
                SaveCampaign
                    | Destinations
                    | Issued
                    | ReviewTerms
                    | Recording
                    | Remove
                    | Move
                    | Uncredit
                    | Review
                    | Pdf
                    | CheckPdf
                    | RemoveReport
                    | ImportReport
                    | RemoveSplit
                    | UpdatePayee
                    | Ledger
                    | Entry
                    | RemoveEntry
                    | Statement
                    | StatementPdf
                    | Discard
                    | Approve
                    | Payment
                    | Resume
                    | Stop
                    | Posts
                    | Connect
                    | Media
                    | Draft
                    | CancelPost
            ) {
                continue;
            }
            if matches!(action, Send | Verify | Request) && (s.signed_in || s.locked) {
                continue;
            }
            if action == Logout && !(s.signed_in || s.locked) {
                continue;
            }
            if matches!(action, Campaign | Upload | Splits | Split | RemoveSplit)
                && s.label.is_empty()
            {
                continue;
            }
            list = list.child(button(
                format!("nav-{action:?}"),
                action.title(),
                action == s.action,
                move |s, _| {
                    if s.busy {
                        return;
                    }
                    let action = if action == Upload { Labels } else { action };
                    s.select(action);
                    if matches!(
                        action,
                        Detail
                            | Sheet
                            | History
                            | Terms
                            | Overview
                            | About
                            | Queue
                            | Labels
                            | Splits
                            | Session
                    ) {
                        s.submit(action);
                    }
                },
            ));
        }
    }
    list
}

fn field(s: &Screen, index: usize, name: &str) -> Form {
    let edit = &s.fields[index];
    let kind = match name {
        "Open file" if s.action == Action::Import => "import",
        "Open file" | "Waveform JSON (optional)" => "open",
        "Save file" => "save",
        "Template" | "Caption" => "multi",
        "IBAN" | "Code" => "secure",
        _ => "field",
    };
    Form(vec![Control {
        kind,
        label: name.into(),
        key: format!("{:?}-{index}", s.action),
        index,
        value: edit.text.clone(),
        ..Default::default()
    }])
}

fn describe(value: &Value, depth: usize, out: &mut String) {
    use std::fmt::Write;
    let indent = "  ".repeat(depth);
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == "token" || v.is_null() {
                    continue;
                }
                if k == "iban" {
                    let suffix = v
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .rev()
                        .take(4)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<String>();
                    let _ = writeln!(out, "{indent}IBAN  •••• {suffix}");
                    continue;
                }
                if let Some(number) = v.as_i64() {
                    let units = number.unsigned_abs();
                    let sign = if number < 0 { "-" } else { "" };
                    if let Some(name) = k.strip_suffix("_micros") {
                        let _ = writeln!(
                            out,
                            "{indent}{}  {sign}{}.{:06}",
                            name.replace('_', " "),
                            units / 1_000_000,
                            units % 1_000_000
                        );
                        continue;
                    }
                    if k == "share_ppm"
                        || (k == "rate" && map.contains_key("before") && map.contains_key("after"))
                    {
                        let _ = writeln!(
                            out,
                            "{indent}Share  {sign}{}.{:04}%",
                            units / 10000,
                            units % 10000
                        );
                        continue;
                    }
                }
                let _ = write!(out, "{indent}{}  ", k.replace('_', " "));
                if v.is_object() || v.is_array() {
                    out.push('\n');
                }
                describe(v, depth + 1, out);
            }
        }
        Value::Array(values) => {
            for v in values {
                describe(v, depth + 1, out);
                out.push('\n');
            }
        }
        Value::String(v) => {
            if let Some(date) = labelkit_core::db::valid_date(v) {
                out.push_str(&campaign::european(date));
            } else {
                out.push_str(v);
            }
            out.push('\n');
        }
        _ => {
            let _ = writeln!(out, "{value}");
        }
    }
}

fn results(s: &Screen, mut pane: Form) -> Form {
    use Action::*;
    if s.result.is_null() {
        return pane;
    }
    if s.action == Search {
        if let Some(rows) = s.result.as_array() {
            if rows.is_empty() {
                return pane.child(body(
                    "No matching releases. Create a release or preview an ERN import.",
                ));
            }
            for (index, release) in rows.iter().enumerate() {
                let id = string(release, "id");
                let title = format!(
                    "{}   ·   {}   /   {} tracks   /   {} missing",
                    string(release, "title"),
                    string(release, "label"),
                    release["tracks"],
                    release["missing"]
                );
                pane = pane.child(button(
                    id.clone(),
                    title,
                    index == s.selected,
                    move |s, _| {
                        if s.busy {
                            return;
                        }
                        s.clear_selection();
                        s.release = id.clone();
                        s.select(Detail);
                        s.submit(Detail);
                    },
                ));
            }
        }
        return pane;
    }
    if s.action == Detail {
        pane = interactions::release(s, pane);
    }
    pane = interactions::related(s, pane);
    let mut summary = String::new();
    describe(&s.result, 0, &mut summary);
    pane = pane.child(body(summary));
    match s.action {
        Campaign => {
            for (file, title) in [
                ("clip.mp4", "Watch local clip"),
                ("still.jpg", "Open local artwork"),
            ] {
                pane = pane.child(button(file, title, false, move |s, _| {
                    if let Err(e) = campaign::preview(&s.render, file) {
                        s.message = e;
                    }
                }));
            }
            if let Some(rows) = s.result["proposals"].as_array() {
                for row in rows {
                    let stage = string(row, "stage");
                    if s.saved_stages.contains(&stage) {
                        continue;
                    }

                    let title = format!("Prepare {} · {} 18:00", stage, string(row, "date"));
                    pane = pane.child(button(stage.clone(), title, false, move |s, _| {
                        s.stage = stage.clone();
                        s.select(Destinations);
                        s.submit(Destinations);
                    }));
                }
            }
            pane
        }
        Import => {
            if s.result["can_apply"] == true {
                pane = pane.child(submit(Apply));
            }
            pane.child(submit(Cancel))
        }
        Posts => {
            if let Some(posts) = s.result["posts"].as_array() {
                for post in posts.iter().filter(|post| post["status"] == "draft") {
                    let post = post.clone();
                    let key = string(&post, "id");
                    let title = format!(
                        "Review for posting · {} · {}",
                        string(&post, "scheduled_at"),
                        string(&post, "caption")
                    );
                    pane = pane.child(button(key, title, false, move |s, _| {
                        if !s.busy {
                            s.select(Publish);
                            s.result = post.clone();
                        }
                    }));
                }
            }
            pane
        }
        Publish if s.result["status"] == "draft" => pane.child(submit(Publish)),
        Preview => pane.child(submit(SaveDraft)),
        ReviewTerms => {
            pane=pane.child(body("The end date is exclusive. This permanent approval replaces only the selected payee’s share during the term. Manual shares apply outside it. Check any issued advance against the payment and complete recoupment history. Approval leaves issued statements unchanged."));
            for phase in ["before", "after"] {
                let shares = s.result["terms"][phase].as_array().into_iter().flatten();
                let residual = 1_000_000_i64
                    - shares
                        .filter_map(|row| row["share_ppm"].as_i64())
                        .sum::<i64>();
                if residual >= 0 {
                    pane = pane.child(body(format!(
                        "Label share {phase} · {}.{:04}%",
                        residual / 10000,
                        residual % 10000
                    )));
                }
            }
            pane=pane.child(button("terms-consent","I verified the payee, signatures, dates, net rate and any advance evidence against the signed agreement.",s.consent,|s,_|s.consent=!s.consent));
            if s.consent {
                pane = pane.child(submit(ConfirmTerms));
            }
            pane.child(submit(CancelTerms))
        }
        Review => {
            let statement = format!(
                "I have reviewed version {} and choose to sign it electronically as {}.",
                s.result["version"]["preview"]["version"],
                string(&s.result, "declared_name")
            );
            pane = pane.child(button("consent", statement, s.consent, |s, _| {
                s.consent = !s.consent
            }));
            if s.consent {
                pane = pane.child(submit(Sign));
            }
            pane.child(submit(CancelSign))
        }
        _ => pane,
    }
}

fn view(s: &Screen) -> (usize, Form) {
    use Action::*;
    let mut list = Form::default();
    let reviewing = !s.sheet.invite.is_empty()
        || matches!(s.action, Preview | Review | ReviewTerms | Import) && !s.result.is_null();
    if !s.busy && !reviewing && s.sender.is_some() {
        list = menu(s);
    }
    let mut pane = Form::default();
    if !s.title.is_empty() {
        pane = pane.child(body(&s.title));
    }
    pane = pane.child(item("heading", s.action.title()));
    if !s.selection.is_empty() {
        pane = pane.child(body(&s.selection));
    }
    if s.action == Sheet && !s.result.is_null() {
        pane = sheet::panel(s, pane);
    } else if s.busy {
        pane = pane.child(body("Working…"));
    } else if s.sender.is_some() {
        if !reviewing
            && !matches!(
                s.action,
                Apply
                    | Cancel
                    | SaveDraft
                    | Sign
                    | CancelSign
                    | ConfirmTerms
                    | CancelTerms
                    | Publish
            )
        {
            if s.action == Upload {
                pane = interactions::assets(s, pane);
            }
            if s.action == Campaign {
                for asset in s.detail["assets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["kind"] == "master")
                {
                    let id = string(asset, "id");
                    let title = string(asset, "path");
                    pane = pane.child(button(
                        id.clone(),
                        title,
                        s.fields[0].text == id,
                        move |s, _| s.fields[0].replace_text(id.clone()),
                    ));
                }
            }
            pane = interactions::selectors(s, pane);
            for (i, &name) in s.action.fields().iter().enumerate() {
                if interactions::bound(s.action, i) {
                    continue;
                }
                pane = pane.child(field(s, i, name));
            }
            let ready = match s.action {
                Entry | Upload => !s.fields[1].text.is_empty(),
                Campaign => !s.fields[0].text.is_empty(),
                _ => true,
            };
            if ready {
                pane = pane.child(submit(s.action));
            }
        }
        if s.action == Preview && reviewing {
            pane = pane.child(button("revise", "Revise draft", false, |s, _| {
                s.result = Value::Null
            }));
        }
        pane = results(s, pane);
    }
    if !s.message.is_empty() {
        pane = pane.child(body(&s.message));
    }
    (list.0.len(), list.child(pane))
}

fn start(s: &mut Screen, check: bool) {
    #[cfg(not(feature = "rehearsal"))]
    if std::env::var_os("LABELKIT_TEST_ID").is_some() {
        panic!("Build with --features rehearsal for disposable automation");
    }
    #[cfg(feature = "rehearsal")]
    if std::env::var_os("LABELKIT_NATIVE_SMOKE").is_none() {
        rehearsal::initialize().expect("Disposable launch failed");
    }
    let (send, requests) = mpsc::channel::<Job>();
    let (reply, replies) = mpsc::channel();
    s.sender = Some(send);
    s.replies = Some(replies);
    let smoke = s.smoke;
    let revoked = s.revoked.clone();
    let identity = s.identity.clone();
    std::thread::spawn(move || {
        #[cfg(feature = "rehearsal")]
        if !smoke {
            rehearsal::serve(requests, |result| {
                let _ = reply.send((None, result));
            });
            return;
        }
        if let Err(message) = workspace::serve(requests, &reply, revoked, smoke, identity) {
            let _ = reply.send((None, Err(message)));
        }
    });
    if smoke {
        s.busy = true;
    } else if check {
        s.submit(Action::Session);
    }
}
fn lock_session(s: &mut Screen, store: &impl auth::Store) {
    let expired = s.identity.take().filter(|id| {
        auth::stored_user(store).as_ref() == Ok(id) && auth::checked_user(store).is_err()
    });
    *s = Screen::new();
    s.locked = expired.is_some();
    s.identity = expired;
    #[cfg(not(test))]
    start(s, false);
    s.select(if s.locked {
        Action::Logout
    } else {
        Action::Send
    });
    s.message = "Session changed or expired. Check your session or sign in again.".into();
}

fn poll(s: &mut Screen) -> bool {
    poll_from(s, &auth::Keychain)
}
fn poll_from(s: &mut Screen, store: &impl auth::Store) -> bool {
    if let Some(rx) = &s.replies {
        match rx.try_recv() {
            Ok((identity, reply)) => {
                let locked = reply.as_ref().is_ok_and(|v| v["locked"].is_string());
                if identity.as_ref().is_some_and(|expected| {
                    let actual = if locked {
                        auth::stored_user(store)
                    } else {
                        auth::checked_user(store)
                    };
                    actual.as_ref() != Ok(expected)
                }) {
                    lock_session(s, store);
                    return true;
                }
                s.identity = identity.clone();
                if s.action == Action::Logout {
                    s.locked = identity.is_some();
                }
                if s.smoke {
                    s.sender = None;
                    s.replies = None;
                    s.busy = false;
                    s.message = match reply {
                        Ok(_) => {
                            eprintln!(
                                "LabelKit native catalogue ready {}",
                                env!("CARGO_PKG_VERSION")
                            );
                            "Catalogue ready".into()
                        }
                        Err(e) => e,
                    };
                } else {
                    s.receive(reply);
                }
                return true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let message = std::mem::take(&mut s.message);
                *s = Screen::new();
                s.message = message;
                if s.message.is_empty() {
                    s.message = "Catalogue service stopped.".into();
                }
                return true;
            }
            _ => {}
        }
    }
    s.ping_if_due()
}

#[cfg(test)]
mod tests {
    use super::*;
    use actions::Action::*;

    #[test]
    fn consent_is_explicit_and_scoped_to_the_review() {
        let (sender, jobs) = mpsc::channel();
        let mut screen = Screen::new();
        screen.smoke = false;
        screen.signed_in = true;
        screen.sender = Some(sender);
        screen.select(Review);
        screen.result = serde_json::json!({"token":"private"});
        screen.submit(Sign);
        assert!(jobs.try_recv().is_err());
        let mut visible = String::new();
        describe(&screen.result, 0, &mut visible);
        assert!(!visible.contains("private"));
        screen.consent = true;
        screen.submit(Sign);
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.review.as_deref(), Some("private"));
        assert!(job.consent);
        assert!(!screen.consent);
        assert!(screen.result.is_null());
        screen.submit(Sign);
        assert!(jobs.try_recv().is_err());
    }

    #[tokio::test]
    async fn offline_reads_match_shared_catalogue_and_royalty_handlers() {
        let db = std::sync::Arc::new(AppState {
            catalogue: Mutex::new(Catalogue::open_in_memory("parity").unwrap()),
            path: PathBuf::new(),
            approval: Mutex::default(),
            signing: Mutex::default(),
            invitations: Default::default(),
            pending_import: Mutex::default(),
        });
        let request = |action: Action| Job {
            sheet: Default::default(),
            fields: vec![String::new(); action.fields().len()],
            action,
            release: String::new(),
            label: String::new(),
            draft: None,
            post: None,
            paths: vec![],
            render: Value::Null,
            review: None,
            consent: false,
        };
        assert_eq!(
            request(Search).execute(&db).await.unwrap(),
            serde_json::to_value(list_releases(&db, String::new()).await.unwrap()).unwrap()
        );
        assert_eq!(
            request(Overview).execute(&db).await.unwrap(),
            serde_json::to_value(royalty_overview(&db).await.unwrap()).unwrap()
        );
        assert!(request(Apply).execute(&db).await.is_err());
        assert!(request(Sign).execute(&db).await.is_err());
    }

    #[test]
    fn signed_out_and_smoke_screens_cannot_dispatch_catalogue_writes() {
        let (sender, jobs) = mpsc::channel();
        let mut screen = Screen::new();
        screen.sender = Some(sender);
        screen.submit(Create);
        screen.smoke = true;
        screen.signed_in = true;
        screen.submit(Create);
        screen.submit(Session);
        assert!(jobs.try_recv().is_err());
    }
}

#[test]
fn money_and_percentages_never_round_through_floats() {
    let mut text = String::new();
    describe(
        &serde_json::json!({"amount_micros":-1,"share_ppm":123456,"iban":"private"}),
        0,
        &mut text,
    );
    assert!(text.contains("-0.000001"));
    assert!(text.contains("12.3456%"));
    assert!(!text.contains("private"));
}

#[tokio::test]
async fn sales_rematch_preserves_the_shell_response() {
    let dir = tempfile::tempdir().unwrap();
    let db = profile::state(
        dir.path().join("catalogue.db"),
        Catalogue::open_in_memory("rematch").unwrap(),
    );
    let response = serde_json::to_value(sales_rematch(&db).await.unwrap()).unwrap();
    assert_eq!(
        response,
        serde_json::json!({"matched":0,"blocked":0,"first_conflict":null})
    );
}
#[test]
fn approval_requires_a_separate_review_and_explicit_consent() {
    use actions::Action::*;
    let (sender, jobs) = mpsc::channel();
    let mut screen = Screen::new();
    screen.sender = Some(sender);
    screen.smoke = false;
    screen.signed_in = true;
    screen.select(ReviewTerms);
    screen.result = serde_json::json!({"token":"pending"});
    screen.submit(ConfirmTerms);
    assert!(jobs.try_recv().is_err());
    screen.consent = true;
    screen.submit(Sign);
    assert!(jobs.try_recv().is_err());
    screen.submit(ConfirmTerms);
    let issued = jobs.try_recv().unwrap();
    assert_eq!(issued.action, ConfirmTerms);
    assert_eq!(issued.review.as_deref(), Some("pending"));
    assert!(issued.consent);
    assert!(!screen.consent);
    assert!(screen.result.is_null());
}
