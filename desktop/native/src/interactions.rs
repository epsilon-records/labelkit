use super::*;
use Action::*;

impl Screen {
    pub(super) fn clear_selection(&mut self) {
        self.release.clear();
        self.label.clear();
        self.title.clear();
        self.detail = Value::Null;
        self.render = Value::Null;
        self.saved_stages.clear();
        self.stage.clear();
    }

    fn accepts_navigation(&self) -> bool {
        self.signed_in
            && !self.smoke
            && self.sheet.invite.is_empty()
            && !self.busy
            && !(matches!(self.action, Preview | Review | ReviewTerms | Import)
                && !self.result.is_null())
    }

    pub(super) fn import_paths(&mut self, paths: &[PathBuf]) {
        if !self.accepts_navigation() || paths.is_empty() {
            return;
        }
        self.select(Import);
        let Some(files) = paths
            .iter()
            .map(|p| p.to_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        else {
            self.message = "Choose files with UTF-8 paths.".into();
            return;
        };
        self.fields[0] = Field::new(files.join("\n"));
        self.paths = files;
        self.submit(Import);
    }

    pub(super) fn drop_files(&mut self, paths: &[PathBuf]) {
        if !self.accepts_navigation() {
            return;
        }
        if paths.iter().all(|p| extension(p) == "xml") {
            self.import_paths(paths);
            return;
        }
        if self.action != Detail || paths.len() != 1 {
            self.message = "Drop ERN files together, or one attachment on a release.".into();
            return;
        }
        let path = &paths[0];
        let Some(name) = path.to_str() else {
            self.message = "Choose a UTF-8 path.".into();
            return;
        };
        let owner = match extension(path).as_str() {
            "wav" | "wave" => {
                let stem = path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or_default();
                let tracks = self.detail["tracks"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let track = tracks
                    .iter()
                    .find(|t| string(&t["recording"], "isrc").eq_ignore_ascii_case(stem))
                    .or_else(|| tracks.get(self.selected));
                let Some(t) = track else {
                    self.message = "Select a track before attaching a master.".into();
                    return;
                };
                string(&t["recording"], "id")
            }
            "jpg" | "jpeg" | "png" => String::new(),
            _ => {
                self.message = "Choose a WAV master or JPEG or PNG cover.".into();
                return;
            }
        };
        self.select(Attach);
        self.fields[0] = Field::new(owner);
        self.fields[1] = Field::new(name);
        self.submit(Attach);
    }

    fn edit(&mut self, record: Value, field: String, track: bool, tx: &mut Effect) {
        let action = if track { Recording } else { Edit };
        self.select(action);
        let i = usize::from(track);
        if track {
            self.fields[0] = Field::new(string(&record, "id"));
        }
        let value = match &record[&field] {
            Value::Null => String::new(),
            Value::String(v) => labelkit_core::db::valid_date(v)
                .map(campaign::european)
                .unwrap_or_else(|| v.clone()),
            other => other.to_string(),
        };
        self.fields[i] = Field::new(field);
        self.fields[i + 1] = Field::new(value);
        tx.focus(format!("{action:?}-{}", i + 1), true);
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn key(s: &mut Screen, e: &KeyEvent, tx: &mut Effect) -> bool {
    if e.key == Key::Escape
        && s.action == Import
        && !s.busy
        && !s.smoke
        && s.signed_in
        && !s.result.is_null()
    {
        s.submit(Cancel);
        return true;
    }
    if !s.accepts_navigation() {
        return false;
    }
    if e.key == Key::Escape && matches!(s.action, Create | Export | Import) {
        let action = if s.release.is_empty() { Search } else { Detail };
        s.select(action);
        s.submit(action);
        return true;
    }
    if e.is_command('n') {
        s.select(Create);
        tx.focus("Create-1", true);
        return true;
    }
    for (shortcut, action) in [('1', Search), ('2', Overview), ('3', Labels)] {
        if e.is_command(shortcut) {
            s.select(action);
            s.submit(action);
            return true;
        }
    }
    if e.is_command('i') {
        s.select(Import);
        tx.import = true;
        return true;
    }
    if e.is_command('e') && !s.label.is_empty() {
        s.select(Export);
        return true;
    }
    if e.is_command('l') {
        if s.action == Search {
            if let Some(id) = s.result.get(s.selected).and_then(|row| row["id"].as_str()) {
                tx.focus(id.to_owned(), true);
            } else {
                tx.focus("run-Search", true);
            }
        } else {
            s.select(Search);
            s.submit(Search);
        }
        return true;
    }
    if e.is_command('f')
        || (matches!(&e.key,Key::Text(c) if c=="/") && !s.fields.iter().any(|f| f.focused))
    {
        if s.action != Search {
            s.select(Search);
        }
        tx.focus("Search-0", true);
        return true;
    }
    if e.key == Key::Escape && matches!(s.action, Edit | Recording | Remove | Track | Attach) {
        s.select(Detail);
        s.submit(Detail);
        return true;
    }
    if !matches!(s.action, Search | Detail) {
        return false;
    }
    let source = if s.action == Search {
        &s.result
    } else {
        &s.result["tracks"]
    };
    let Some(rows) = source.as_array() else {
        return false;
    };
    let Some(current) = rows.get(s.selected) else {
        return false;
    };
    let locked = s.action == Detail && !s.result["release"]["locked_at"].is_null();
    let typing = s.fields.iter().any(|field| field.focused);
    let up = e.key == Key::Up || (!typing && matches!(&e.key,Key::Text(c) if c=="k"));
    let down = e.key == Key::Down || (!typing && matches!(&e.key,Key::Text(c) if c=="j"));
    if up || down {
        let delta = if up { -1 } else { 1 };
        if e.mods.alt && s.action == Detail {
            if locked
                || destination(
                    &s.result,
                    current["disc"].as_i64().unwrap_or_default(),
                    current["position"].as_i64().unwrap_or_default(),
                    delta,
                )
                .is_none()
            {
                return true;
            }
            let disc = current["disc"].to_string();
            let position = current["position"].to_string();
            s.select(Move);
            s.fields = vec![
                Field::new(disc),
                Field::new(position),
                Field::new(delta.to_string()),
            ];
            s.submit(Move);
        } else {
            s.selected = s
                .selected
                .saturating_add_signed(delta as isize)
                .min(rows.len() - 1);
        }
        return true;
    }
    if locked {
        return false;
    }
    if e.key == Key::Enter && !s.fields.iter().any(|f| f.focused) {
        if s.action == Search {
            let id = string(current, "id");
            s.clear_selection();
            s.release = id;
            s.select(Detail);
            s.submit(Detail);
        } else {
            s.edit(current["recording"].clone(), "title".into(), true, tx);
        }
        return true;
    }
    if s.action == Detail && matches!(e.key, Key::Backspace | Key::Delete) {
        let fields = vec![
            Field::new(current["disc"].to_string()),
            Field::new(current["position"].to_string()),
        ];
        s.select(Remove);
        s.fields = fields;
        return true;
    }
    false
}

pub(super) fn destination(detail: &Value, disc: i64, position: i64, delta: i64) -> Option<usize> {
    let target = position.checked_add(delta)?;
    rows(&detail["tracks"])
        .iter()
        .position(|row| row["disc"] == disc && row["position"] == target)
}

pub(super) fn release(s: &Screen, mut pane: Form) -> Form {
    if let Some(tracks) = s.result["tracks"].as_array() {
        for (index, t) in tracks.iter().enumerate() {
            let name = format!(
                "{}.{}   {}   ·   {}",
                t["disc"],
                t["position"],
                string(&t["recording"], "title"),
                string(&t["recording"], "isrc")
            );
            pane = pane.child(button(
                format!("track-{index}"),
                name,
                index == s.selected,
                move |s, _| s.selected = index,
            ));
        }
    }
    if !s.result["release"]["locked_at"].is_null() {
        return pane;
    }
    let selected = &s.result["tracks"][s.selected];
    if let Some(recording) = selected["recording"]["id"].as_str() {
        for action in [Credit, Attach] {
            pane = pane.child(choose(
                action,
                format!("{} · selected track", action.title()),
                vec![recording.to_owned()],
            ));
        }
        let position = vec![
            selected["disc"].to_string(),
            selected["position"].to_string(),
        ];
        pane = pane.child(choose(
            Remove,
            "Review track removal".into(),
            position.clone(),
        ));
        for (title, offset) in [("Move up", "-1"), ("Move down", "1")] {
            let mut values = position.clone();
            values.push(offset.to_owned());
            pane = pane.child(choose(Move, title.into(), values));
        }
    }
    for credit in rows(&s.result["credits"])
        .iter()
        .chain(rows(&selected["artists"]))
    {
        pane = pane.child(choose(
            Uncredit,
            format!(
                "Review credit removal · {} · {}",
                string(credit, "name"),
                string(credit, "role")
            ),
            vec![string(credit, "id")],
        ));
    }
    for (record, track) in [
        (&s.result["release"], false),
        (&s.result["tracks"][s.selected]["recording"], true),
    ] {
        let Some(fields) = record.as_object() else {
            continue;
        };
        pane = pane.child(body(if track {
            "Selected recording"
        } else {
            "Release metadata"
        }));
        for (field, v) in fields {
            if matches!(
                field.as_str(),
                "id" | "label_id" | "upc" | "isrc" | "updated_at" | "locked_at"
            ) {
                continue;
            }
            let mut value = String::new();
            if !v.is_null() {
                describe(v, 0, &mut value);
            }
            let label = format!("{}    {}", field.replace('_', " "), value.trim());
            let field = field.clone();
            pane = pane.child(button(
                format!("edit-{track}-{field}"),
                label,
                false,
                move |s, tx| {
                    let record = if track {
                        &s.result["tracks"][s.selected]["recording"]
                    } else {
                        &s.result["release"]
                    };
                    s.edit(record.clone(), field.clone(), track, tx);
                },
            ));
        }
    }
    pane
}

#[test]
fn multi_file_drop_is_preview_only_and_cannot_replace_pending_review() {
    let mut s = Screen::new();
    s.smoke = false;
    s.signed_in = true;
    let (sender, jobs) = mpsc::channel();
    s.sender = Some(sender);
    let paths = [PathBuf::from("a.xml"), PathBuf::from("b.XML")];
    s.drop_files(&paths);
    let job = jobs.try_recv().unwrap();
    assert_eq!(job.action, Import);
    assert_eq!(job.paths.len(), 2);
    s.receive(Ok(serde_json::json!({"can_apply":true})));
    s.drop_files(&paths);
    assert!(jobs.try_recv().is_err());
    s.submit(Cancel);
    assert_eq!(jobs.try_recv().unwrap().action, Cancel);
}

/// Populate the editor from a selected row. Opening an editor never submits a mutation.
fn choose(action: Action, label: String, values: Vec<String>) -> Form {
    button(
        format!("choose-{action:?}-{}-{label}", values[0]),
        label.clone(),
        false,
        move |s, _| {
            if s.busy {
                return;
            }
            let options = if action == Entry {
                rows(&s.result["recoupment_releases"])
                    .iter()
                    .filter_map(|row| {
                        Some((row[0].as_str()?.to_owned(), row[1].as_str()?.to_owned()))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            s.select(action);
            s.choices = options;
            s.selection = label.clone();
            for (field, value) in s.fields.iter_mut().zip(&values) {
                field.replace_text(value.clone());
            }
            if matches!(action, Ledger | Statement | Posts | Issued) {
                s.submit(action);
            }
        },
    )
}

// Bound IDs and digests can only come from native record selections.
pub(super) fn bound(action: Action, i: usize) -> bool {
    matches!(
        (action, i),
        (
            Recording
                | Credit
                | Attach
                | Uncredit
                | Review
                | Pdf
                | CheckPdf
                | RemoveReport
                | RemoveSplit
                | UpdatePayee
                | Ledger
                | RemoveEntry
                | Statement
                | StatementPdf
                | Discard
                | Approve
                | Payment
                | Resume
                | Stop
                | Posts
                | CancelPost
                | Campaign,
            0
        ) | (Move | Remove | Upload | Connect, _)
            | (Issued | Entry | SaveCampaign, 0..=2)
            | (ReviewTerms, 0..=2 | 4)
            | (Media, 0 | 2 | 3)
            | (Draft, 0..=2 | 5)
    )
}

pub(super) fn selectors(s: &Screen, mut pane: Form) -> Form {
    let index = match s.action {
        Draft => return pane.child(body(format!("Selected media · {}", s.fields[5].text))),
        Remove | Move => {
            return pane.child(body(format!(
                "Track {}.{}",
                s.fields[0].text, s.fields[1].text
            )));
        }
        Entry => 1,
        ReviewTerms => 4,
        _ => return pane,
    };
    if s.action == Entry && s.choices.is_empty() {
        return pane.child(body("No release has recoupment enabled."));
    }
    pane = pane.child(body(if s.action == Entry {
        "Choose a release for this advance."
    } else {
        "For a nonzero advance, choose the issued entry and verify its payment history. Leave the evidence blank for zero advances."
    }));
    if s.action == ReviewTerms {
        pane = pane.child(button(
            "no-advance",
            "No new advance",
            s.fields[index].text.is_empty(),
            |s, _| {
                for field in &mut s.fields[4..] {
                    field.text.clear();
                }
            },
        ));
    }
    for (id, label) in &s.choices {
        let id = id.clone();
        pane = pane.child(button(
            format!("select-{index}-{id}"),
            label,
            s.fields[index].text == id,
            move |s, _| {
                if index == 4 && s.fields[index].text != id {
                    for field in &mut s.fields[5..] {
                        field.text.clear();
                    }
                }
                s.fields[index].replace_text(id.clone());
            },
        ));
    }
    pane
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn related(s: &Screen, mut pane: Form) -> Form {
    let v = &s.result;
    match s.action {
        Destinations => {
            let Some(proposal) = rows(&s.render["proposals"])
                .iter()
                .find(|r| r["stage"] == s.stage)
            else {
                return pane.child(body("Render the campaign again before preparing a draft."));
            };
            let mut found = false;
            for target in rows(v) {
                let account = &target["account"];
                if account["connected"] != true || target["label"] != s.render["label"] {
                    continue;
                }
                let formats: &[&str] = match account["platform"].as_str() {
                    Some("instagram") => &["image", "video"],
                    Some("tiktok") => &["video"],
                    _ => continue,
                };
                for format in formats {
                    let caption = format!(
                        "{}\n\n{}",
                        string(proposal, "caption"),
                        string(proposal, "hashtags")
                    );
                    pane = pane.child(choose(
                        SaveCampaign,
                        format!(
                            "{} · @{} · {} · {format}",
                            string(target, "label"),
                            string(account, "handle"),
                            string(account, "platform")
                        ),
                        vec![
                            string(target, "org"),
                            string(account, "id"),
                            format.to_string(),
                            caption,
                        ],
                    ));
                    found = true;
                }
            }
            if !found {
                pane = pane.child(body("Connect an account for this release’s label first."));
            }
        }
        Terms => {
            pane=pane.child(body("Choose an existing payee independently of the signer names. Review the signed agreement before approving."));
            for version in rows(&v["versions"]) {
                let Some(signature) = rows(&version["signatures"]).last() else {
                    continue;
                };
                let digest = string(&version["preview"], "digest");
                if rows(&v["history"])
                    .iter()
                    .any(|term| term["digest"] == digest)
                {
                    continue;
                }
                let pdf = string(signature, "pdf_digest");
                for payee in rows(&v["payees"]) {
                    let (Some(id), Some(name)) = (payee[0].as_str(), payee[1].as_str()) else {
                        continue;
                    };
                    pane = pane.child(choose(
                        Issued,
                        format!("Version {} · {name} · {id}", version["preview"]["version"]),
                        vec![digest.clone(), pdf.clone(), id.into()],
                    ));
                }
            }
        }
        History => {
            for version in rows(v) {
                let preview = &version["preview"];
                let version_number = &preview["version"];
                let digest = string(preview, "digest");
                pane = pane.child(choose(
                    Review,
                    format!("Review version {version_number} for signing"),
                    vec![digest],
                ));
                for (i, signature) in rows(&version["signatures"]).iter().enumerate() {
                    let digest = string(signature, "pdf_digest");
                    for action in [Pdf, CheckPdf] {
                        pane = pane.child(choose(
                            action,
                            format!(
                                "{} · version {version_number} · signature {}",
                                action.title(),
                                i + 1
                            ),
                            vec![digest.clone()],
                        ));
                    }
                }
            }
        }
        Labels => {
            for label in rows(v) {
                let id = string(label, "org_id");
                let name = string(label, "name");
                if id.is_empty() {
                    continue;
                }
                pane = pane.child(choose(Posts, name.clone(), vec![id.clone()]));
                if !s.release.is_empty() && !s.label.is_empty() {
                    pane = pane.child(choose(
                        Upload,
                        format!("Choose files for {name}"),
                        vec![id.clone()],
                    ));
                }
                for platform in ["instagram", "tiktok"] {
                    pane = pane.child(choose(
                        Connect,
                        format!("Connect {platform} · {name}"),
                        vec![id.clone(), platform.into()],
                    ));
                }
            }
        }
        Posts => {
            for post in rows(&v["posts"]) {
                if !matches!(
                    post["status"].as_str(),
                    Some("draft" | "approved" | "failed")
                ) {
                    continue;
                }
                let name = string(post, "caption");
                pane = pane.child(choose(
                    CancelPost,
                    format!("Review cancellation · {name}"),
                    vec![string(post, "id")],
                ));
                if post["status"] == "failed"
                    && post["pending_ref"].as_str().is_some_and(|s| !s.is_empty())
                {
                    pane = pane.child(body(
                        "This post may already be live. Check the platform before trying again.",
                    ));
                    continue;
                }
                let mut values = vec![string(post, "id"), s.fields[0].text.clone()];
                values.extend(
                    [
                        "account_id",
                        "kind",
                        "caption",
                        "media_path",
                        "scheduled_at",
                        "release_ref",
                    ]
                    .map(|key| string(post, key)),
                );
                pane = pane.child(choose(Draft, format!("Edit post · {name}"), values));
            }
            for account in rows(&v["accounts"]) {
                if account["connected"] == true {
                    pane = pane.child(choose(
                        Media,
                        format!(
                            "Upload media for @{} · {}",
                            string(account, "handle"),
                            string(account, "platform")
                        ),
                        vec![
                            s.fields[0].text.clone(),
                            String::new(),
                            string(account, "id"),
                            string(account, "platform"),
                        ],
                    ));
                }
            }
        }
        Queue => {
            for transfer in rows(v) {
                if super::transfers::delay(&string(transfer, "status")).is_some() {
                    for action in [Resume, Stop] {
                        pane = pane.child(choose(
                            action,
                            format!(
                                "{} · {} · {}/{}",
                                action.title(),
                                string(transfer, "name"),
                                transfer["done"],
                                transfer["total"]
                            ),
                            vec![string(transfer, "id")],
                        ));
                    }
                }
            }
        }
        Report => {
            let mut values = vec![
                s.fields[0].text.clone(),
                s.fields[1].text.clone(),
                String::new(),
                String::new(),
            ];
            let mapping = &v["preview"]["saved"];
            if mapping.is_object() {
                for k in [
                    "isrc",
                    "upc",
                    "store",
                    "territory",
                    "units",
                    "net",
                    "gross",
                    "fee_percent",
                    "currency_column",
                    "currency",
                    "decimal",
                ] {
                    values.push(string(mapping, k));
                }
            }
            pane = pane.child(choose(
                ImportReport,
                "Map columns and set report dates".into(),
                values,
            ));
        }
        Ledger => {
            for entry in rows(v).iter().filter(|e| e["statement_id"].is_null()) {
                let date = labelkit_core::db::valid_date(&string(entry, "on_date"))
                    .map(campaign::european)
                    .unwrap_or_default();
                pane = pane.child(choose(
                    RemoveEntry,
                    format!(
                        "Review removal · {} · {date} · {}",
                        string(entry, "kind"),
                        string(entry, "note")
                    ),
                    vec![string(entry, "id")],
                ));
            }
        }
        Overview => {
            for report in rows(&v["reports"]).iter().filter(|r| r["closed"] == false) {
                pane = pane.child(choose(
                    RemoveReport,
                    format!(
                        "Review removal · {} · {}",
                        string(report, "source"),
                        string(report, "file_name")
                    ),
                    vec![string(report, "id")],
                ));
            }
            for summary in rows(&v["payees"]) {
                let payee = &summary["payee"];
                let name = string(payee, "name");
                let id = string(payee, "id");
                pane = pane
                    .child(choose(Ledger, format!("Ledger · {name}"), vec![id.clone()]))
                    .child(choose(
                        Entry,
                        format!("Record advance · {name}"),
                        vec![id.clone(), String::new(), "advance".into()],
                    ))
                    .child(choose(
                        UpdatePayee,
                        format!("Edit · {name}"),
                        vec![id, string(payee, "email"), string(payee, "iban")],
                    ));
            }
            for statement in rows(&v["statements"]) {
                for action in [Statement, StatementPdf] {
                    let end = labelkit_core::db::valid_date(&string(statement, "period_end"))
                        .map(campaign::european)
                        .unwrap_or_default();
                    pane = pane.child(choose(
                        action,
                        format!(
                            "{} · {} · {} · {end}",
                            action.title(),
                            string(statement, "payee"),
                            string(statement, "currency")
                        ),
                        vec![string(statement, "id")],
                    ));
                }
            }
            for run in rows(&v["payouts"]) {
                let action = if run["approved_at"].is_null() {
                    pane = pane.child(choose(
                        Discard,
                        format!("Review discard · {}", string(run, "id")),
                        vec![string(run, "id")],
                    ));
                    Approve
                } else {
                    Payment
                };
                pane = pane.child(choose(
                    action,
                    format!(
                        "{} · {} · {}",
                        action.title(),
                        string(run, "currency"),
                        string(run, "id")
                    ),
                    vec![string(run, "id")],
                ));
            }
        }
        Splits => {
            pane = pane.child(button(
                "review-split-sheet",
                Sheet.title(),
                false,
                |s, _| {
                    s.select(Sheet);
                    s.submit(Sheet);
                },
            ));
            for split in rows(v) {
                pane = pane.child(choose(
                    RemoveSplit,
                    format!("Review removal · {}", string(split, "payee")),
                    vec![string(split, "payee_id")],
                ));
            }
        }
        _ => {}
    }
    pane
}

#[test]
fn native_clicks_and_keyboard_dispatch_search_and_export_without_network() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.signed_in = true;
    s.sender = Some(sender);
    s.select(Search);
    let mut app = Harness(s);
    assert!(app.find("run-Search").is_some());
    app.click("run-Search");
    assert_eq!(jobs.try_recv().unwrap().action, Search);
    app.update(|s, tx| {
        s.receive(Ok(Value::Array(Vec::new())));
        let event = KeyEvent {
            key: Key::Command('l'),
            mods: Mods {
                cmd: true,
                ..Default::default()
            },
        };
        assert!(key(s, &event, tx));
        assert_eq!(s.action, Search);
        let export = KeyEvent {
            key: Key::Command('e'),
            mods: event.mods,
        };
        assert!(!key(s, &export, tx));
    });
    assert!(jobs.try_recv().is_err());
}

fn toggle(list: &str, id: &str) -> String {
    let mut ids = list
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    if ids.contains(&id) {
        ids.retain(|v| *v != id)
    } else {
        ids.push(id)
    }
    ids.join(",")
}

pub(super) fn assets(s: &Screen, mut pane: Form) -> Form {
    for asset in rows(&s.detail["assets"]) {
        let id = string(asset, "id");
        let selected = s.fields[1].text.split(',').any(|v| v.trim() == id);
        pane = pane.child(button(
            format!("asset-{id}"),
            string(asset, "path"),
            selected,
            move |s, _| {
                let next = toggle(&s.fields[1].text, &id);
                s.fields[1].replace_text(next);
            },
        ));
    }
    pane
}

#[test]
fn transfer_selection_does_not_dispatch_or_match_partial_ids() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.signed_in = true;
    s.sender = Some(sender);
    s.select(Upload);
    s.fields[1].replace_text(toggle("12, 123", "12"));
    assert_eq!(s.fields[1].text, "123");
    assert!(jobs.try_recv().is_err());
    s.submit(Upload);
    assert_eq!(jobs.try_recv().unwrap().fields[1], "123");
}

#[test]
fn offline_session_opens_search_and_logout_clears_release_context() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.sender = Some(sender);
    s.select(Session);
    s.receive(Ok(serde_json::json!({"signed_in":true,"offline":true})));
    assert!(s.account.contains("Offline"));
    assert_eq!(jobs.try_recv().unwrap().action, Search);
    s.receive(Ok(Value::Array(Vec::new())));
    s.submit(Logout);
    assert_eq!(jobs.try_recv().unwrap().action, Logout);
    s.receive(Ok(Value::Null));
    assert!(!s.signed_in);
    assert!(s.detail.is_null());
    assert_eq!(s.action, Send);
    s.submit(Upload);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn native_sign_in_retry_offline_search_and_sign_out_without_network() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.sender = Some(sender);
    s.select(Send);
    s.fields[0] = Field::new("offline@example.invalid");
    let mut app = Harness(s);
    for action in [Send, Verify, Verify, Logout] {
        let key = format!("run-{action:?}");
        assert!(app.find(&key).is_some());
        app.click(&key);
        let request = jobs.try_recv().unwrap();
        assert_eq!(request.action, action);
        app.update(|s,_|match action{
            Send=>{
                s.receive(Ok(Value::Null));
                assert_eq!(s.fields[0].text,"offline@example.invalid");
                s.fields[1].insert("123456");
            }
            Verify if request.fields[1]=="123456"=>{
                s.receive(Err("Expired code".into()));
                assert!(s.fields[1].text.is_empty());
                s.fields[1].insert("654321");
            }
            Verify=>{
                assert_eq!(request.fields[1],"654321");
                s.receive(Ok(serde_json::json!({"signed_in":true,"email":"offline@example.invalid","offline":true})));
                assert_eq!(jobs.try_recv().unwrap().action,Search);
                s.receive(Ok(Value::Array(Vec::new())));
                assert!(s.account.contains("Offline"));
                s.select(Logout);
            }
            Logout=>{
                s.receive(Ok(Value::Null));
                assert_eq!(s.action,Send);
                assert!(s.account.is_empty());
                assert!(!s.signed_in);
            }
            _=>unreachable!(),
        });
    }
    assert!(jobs.try_recv().is_err());
}

#[test]
fn approval_requires_the_reviewed_post_revision_and_cannot_repeat() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.sender = Some(sender);
    s.signed_in = true;
    s.smoke = false;
    s.select(Publish);
    s.result = serde_json::json!({"status":"draft","id":"pending"});
    s.submit(Publish);
    assert!(jobs.try_recv().is_err());
    s.result["updated_at"] = Value::from("revision");
    s.submit(Publish);
    assert_eq!(
        jobs.try_recv().unwrap().post,
        Some(("pending".into(), "revision".into()))
    );
    s.receive(Err("Changed since review".into()));
    s.submit(Publish);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn refreshed_account_discards_previous_review_media_and_paths() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.sender = Some(sender);
    s.signed_in = true;
    s.account = "first@example.invalid".into();
    s.release = uuid::Uuid::now_v7().to_string();
    s.label = uuid::Uuid::now_v7().to_string();
    s.consent = true;
    s.paths.push("pending.xml".into());
    s.render = Value::Bool(true);
    s.saved_stages.push("pending".into());
    s.result = serde_json::json!({"token":"pending"});
    s.receive(Ok(
        serde_json::json!({"signed_in":true,"email":"second@example.invalid"}),
    ));
    assert_eq!(jobs.try_recv().unwrap().action, Search);
    assert_eq!(s.account, "second@example.invalid");
    assert!(s.release.is_empty() && s.label.is_empty());
    assert!(s.paths.is_empty() && s.saved_stages.is_empty());
    assert!(s.render.is_null() && s.result.is_null() && !s.consent);
}

#[test]
fn position_navigation_stays_on_the_same_disc_and_preserves_selection() {
    let positions = serde_json::json!({"tracks":[{"disc":1,"position":1},{"disc":1,"position":2},{"disc":2,"position":1}]});
    assert_eq!(destination(&positions, 1, 1, 1), Some(1));
    assert_eq!(destination(&positions, 1, 2, 1), None);
    assert_eq!(destination(&positions, 2, 1, -1), None);
    let mut s = Screen::new();
    s.detail = positions;
    s.select(Move);
    s.fields = vec![Field::new("1"), Field::new("1"), Field::new("1")];
    s.receive(Ok(Value::Null));
    assert_eq!(s.selected, 1);
    s.receive(Ok(serde_json::json!({"tracks":[]})));
    assert_eq!(s.selected, 0);
}

#[test]
fn destination_selection_requires_a_release_and_explicit_submission() {
    let (sender, jobs) = mpsc::channel();
    let mut s = Screen::new();
    s.smoke = false;
    s.signed_in = true;
    s.sender = Some(sender);
    s.select(Labels);
    s.result = serde_json::json!([{"org_id":"destination","name":"Selected"}]);
    let key = "choose-Upload-destination-Choose files for Selected";
    let mut host = Harness(s);
    assert!(host.find(key).is_none());
    host.0.release = "release".into();
    host.0.label = "local".into();
    host.click(key);
    assert_eq!(host.0.action, Upload);
    assert_eq!(host.0.fields[0].text, "destination");
    assert!(host.0.fields[1].text.is_empty());
    assert!(jobs.try_recv().is_err());
}

#[cfg(test)]
mod native_selections {
    use super::*;
    use serde_json::json;

    fn start(action: Action, result: Value) -> (Harness, Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut s = Screen::new();
        s.smoke = false;
        s.signed_in = true;
        s.sender = Some(sender);
        s.select(action);
        s.result = result;
        (Harness(s), jobs)
    }

    #[test]
    fn internal_identifiers_are_never_editable() {
        for (_, group) in Action::GROUPS {
            for &action in *group {
                for (i, name) in action.fields().iter().enumerate() {
                    if name
                        .split_whitespace()
                        .any(|w| matches!(w, "ID" | "IDs" | "digest"))
                        || *name == "Issued advance entry"
                    {
                        assert!(bound(action, i), "{action:?} exposes {name}");
                    }
                }
            }
        }
        let (mut ui, _) = start(Search, Value::Null);
        ui.0.label = "selected".into();
        for action in [
            Entry,
            ReviewTerms,
            Issued,
            SaveCampaign,
            Media,
            Draft,
            UpdatePayee,
            Posts,
            Payment,
            Recording,
            Move,
            Remove,
        ] {
            assert!(ui.find(&format!("nav-{action:?}")).is_none());
        }
    }

    #[test]
    fn advance_requires_explicit_enabled_release_and_keeps_payee_bound() {
        let (mut ui, jobs) = start(
            Overview,
            json!({
                "payees":[{"payee":{"id":"p","name":"Selected"}}],
                "recoupment_releases":[["r","Eligible"]]
            }),
        );
        ui.click("choose-Entry-p-Record advance · Selected");
        assert!(ui.find("run-Entry").is_none());
        ui.click("select-1-r");
        assert!(jobs.try_recv().is_err());
        ui.click("run-Entry");
        let job = jobs.try_recv().unwrap();
        assert_eq!(&job.fields[..3], ["p", "r", "advance"]);
        ui.0.receive(Ok(json!("saved")));
        assert_eq!(jobs.try_recv().unwrap().action, Overview);
        assert!(ui.find("run-Entry").is_none());
    }

    #[test]
    fn issued_entry_is_scoped_to_the_chosen_payee_and_changes_reset_evidence() {
        let (mut ui, jobs) = start(
            Terms,
            json!({
                "versions":[{"preview":{"version":1,"digest":"doc"},"signatures":[{"pdf_digest":"pdf"}]}],
                "payees":[["payee","Selected"]]
            }),
        );
        ui.click("choose-Issued-doc-Version 1 · Selected · payee");
        let read = jobs.try_recv().unwrap();
        assert_eq!(read.action, Issued);
        assert_eq!(read.fields, ["doc", "pdf", "payee"]);
        ui.0.receive(Ok(json!([{"id":"one"},{"id":"two"}])));
        ui.click("select-4-one");
        ui.0.fields[5].insert("old payment");
        ui.click("select-4-two");
        assert!(ui.0.fields[5].text.is_empty());
        assert_eq!(ui.0.fields[4].text, "two");
        ui.click("no-advance");
        assert!(ui.0.fields[4].text.is_empty());
        assert!(jobs.try_recv().is_err());
        ui.click("run-ReviewTerms");
        let review = jobs.try_recv().unwrap();
        assert_eq!(&review.fields[..3], ["doc", "pdf", "payee"]);
        assert!(!review.consent);
    }

    #[test]
    fn campaign_selects_only_connected_matching_accounts_and_supported_formats() {
        let (mut ui, jobs) = start(
            Campaign,
            json!({
                "label":"Selected","proposals":[{"stage":"Release day","caption":"Caption","hashtags":"#tag"}]
            }),
        );
        ui.0.render = ui.0.result.clone();
        ui.click("Release day");
        assert_eq!(jobs.try_recv().unwrap().action, Destinations);
        ui.0.receive(Ok(json!([
            {"org":"o","label":"Selected","account":{"id":"a","platform":"tiktok","handle":"ok","connected":true}},
            {"org":"x","label":"Other","account":{"id":"b","platform":"instagram","handle":"wrong","connected":true}},
            {"org":"o","label":"Selected","account":{"id":"c","platform":"instagram","handle":"offline","connected":false}}
        ])));
        let keys = view(&ui.0)
            .1
            .0
            .into_iter()
            .filter(|c| c.key.starts_with("choose-SaveCampaign"))
            .map(|c| c.key)
            .collect::<Vec<_>>();
        assert_eq!(keys.len(), 1);
        ui.click(&keys[0]);
        assert!(jobs.try_recv().is_err());
        ui.click("run-SaveCampaign");
        assert_eq!(
            &jobs.try_recv().unwrap().fields[..4],
            ["o", "a", "video", "Caption\n\n#tag"]
        );
    }

    #[test]
    fn account_and_uploaded_media_follow_draft_without_publishing() {
        let (mut ui, jobs) = start(
            Posts,
            json!({"accounts":[{"id":"a","handle":"chosen","platform":"instagram","connected":true}]}),
        );
        ui.0.fields[0] = Field::new("org");
        ui.click("choose-Media-org-Upload media for @chosen · instagram");
        ui.0.fields[1] = Field::new("local.jpg");
        assert!(jobs.try_recv().is_err());
        ui.click("run-Media");
        assert_eq!(jobs.try_recv().unwrap().action, Media);
        ui.0.receive(Ok(json!("uploaded.jpg")));
        assert!(jobs.try_recv().is_err());
        ui.click("run-Draft");
        let draft = jobs.try_recv().unwrap();
        assert_eq!(draft.action, Draft);
        assert_eq!(
            &draft.fields[..6],
            ["", "org", "a", "image", "", "uploaded.jpg"]
        );
        assert!(draft.post.is_none());
        ui.0.receive(Ok(json!("saved")));
        let refresh = jobs.try_recv().unwrap();
        assert_eq!(refresh.action, Posts);
        assert_eq!(refresh.fields, ["org"]);
        assert!(ui.find("run-Draft").is_none());
    }
}
