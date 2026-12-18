//! Server-held, single-use forms. Keep one current page per private session,
//! replacing it on restart. Submit all form pairs (including duplicates) via
//! an integrity-checked POST. On failure discard the page and start again.
use super::*;
use crate::test_host::{Review, TestHost};

pub struct OwnerPage {
    token: String,
    stage: Stage,
}

enum Stage {
    Choose(CatalogueDraft, DeliveryFacts, Vec<Value>),
    Approve(CatalogueDraft, DeliveryFacts, u32),
    Confirm(Review),
    Change(Change),
    Cancelled,
    Queued(JobId, u32),
}

#[derive(PartialEq)]
struct Targets {
    latest: BTreeMap<StoreId, (JobId, crate::StoreStatus)>,
    stores: Vec<StoreId>,
}

impl Targets {
    // History is release-scoped and locked in job order. Never fall back to
    // an older live result when the newest result for a store is rejected.
    fn read(
        history: &crate::Queue<()>,
        action: Action,
        version: u32,
    ) -> Result<Self, StorageError> {
        use crate::{JobState, StoreState};
        let mut latest = BTreeMap::new();
        for job in &history.jobs {
            if !matches!(job.state, JobState::Accepted(_) | JobState::Rejected(_)) {
                return Err(StorageError::Catalogue);
            }
            if matches!(job.state, JobState::Accepted(_)) {
                let prior = job.submission().version;
                if version < prior || (action == Action::Update && version == prior) {
                    return Err(StorageError::Catalogue);
                }
            }
            for (store, status) in job.store_statuses() {
                latest.insert(store, (job.id, status));
            }
        }
        let mut stores = Vec::new();
        for (store, (_, status)) in &latest {
            match status.state {
                StoreState::Live if status.action != Action::Takedown => stores.push(store.clone()),
                StoreState::Rejected(_) | StoreState::TakenDown => {}
                _ => return Err(StorageError::Catalogue),
            }
        }
        if stores.is_empty() || action == Action::NewRelease {
            return Err(StorageError::Catalogue);
        }
        Ok(Self { latest, stores })
    }
}

struct Change {
    release: CatalogueRelease,
    action: Action,
    targets: Targets,
}

impl TestHost<'_> {
    /// Start a separate simulation after approval. Keep the page server-side.
    pub fn review_change(
        &mut self,
        cookie: &str,
        release: &str,
        action: Action,
    ) -> Result<OwnerPage, StorageError> {
        self.authenticated(cookie, |mut tx| {
            let release = CatalogueRelease::load(&mut tx, release)?;
            let history = DurableQueue::history(&mut tx, &release.tenant, &release.release)?;
            if CatalogueRelease::load(&mut tx, &release.release)? != release {
                return Err(StorageError::Catalogue);
            }
            let targets = Targets::read(&history, action, release.version)?;
            let approved = tx
                .query(
                    "SELECT version FROM delivery.versions
                 WHERE tenant=$1::text::uuid AND release=$2::text::uuid",
                    &[&release.tenant, &release.release],
                )?
                .into_iter()
                .map(|r| r.try_get::<_, i64>(0))
                .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
            if targets
                .latest
                .values()
                .any(|(_, status)| !approved.contains(&i64::from(status.version)))
            {
                return Err(StorageError::Catalogue);
            }
            Ok(OwnerPage {
                token: token(&mut tx)?,
                stage: Stage::Change(Change {
                    release,
                    action,
                    targets,
                }),
            })
        })
    }
}

impl Change {
    fn confirmation(&self) -> String {
        format!("{:?}-{}", self.action, self.release.version)
    }

    fn html(&self, token: &str) -> String {
        let r = &self.release.source["release"];
        let mut html = format!(
            "<h1>Simulated {:?}</h1><p>{} · {} · UPC {}<br>Web release {} · Version {}</p><h2>Affected stores</h2><ul>",
            self.action,
            text(&r["title"]),
            text(&self.release.source["label"]["name"]),
            text(&r["upc"]),
            text(&r["id"]),
            self.release.version
        );
        for store in &self.targets.stores {
            let (job, status) = &self.targets.latest[store];
            html += &status_item(store, status, *job);
        }
        html + &format!(
            r#"</ul><form method="post"><input type="hidden" name="page" value="{token}"><label><input type="checkbox" name="confirm" value="{}" required> I confirm this simulated {:?} for all listed stores</label><button>Queue simulated {:?}</button></form>
            <form method="post"><input type="hidden" name="page" value="{token}"><button name="cancel" value="1">Cancel</button></form>"#,
            self.confirmation(),
            self.action,
            self.action
        )
    }

    fn enqueue(self, tx: Transaction<'_>, now: SystemTime) -> Result<JobId, StorageError> {
        let version = self.release.version;
        let message = format!("test-{}-{version}-{:?}", self.release.release, self.action);
        self.release.enqueue_checked(
            tx,
            &ern::Header {
                sender_dpid: "PADPIDATESTONLY",
                recipient_dpid: "PADPIDATESTRECIPIENT",
                message_id: &message,
                created: now.into(),
            },
            now,
            |history| {
                if Targets::read(history, self.action, version)? != self.targets {
                    return Err(StorageError::Catalogue);
                }
                Ok((self.action, self.targets.stores))
            },
        )
    }
}

fn token(tx: &mut Transaction<'_>) -> Result<String, StorageError> {
    Ok(tx
        .query_one("SELECT gen_random_uuid()::text", &[])?
        .try_get(0)?)
}

fn required(value: &Value) -> Result<&str, StorageError> {
    value.as_str().ok_or(StorageError::Catalogue)
}

impl TestHost<'_> {
    /// Supply trusted ERN facts for this release. No metadata is guessed.
    pub fn choose_media(
        &mut self,
        cookie: &str,
        release: &str,
        facts: DeliveryFacts,
    ) -> Result<OwnerPage, StorageError> {
        self.authenticated(cookie, |mut tx| {
            let draft = CatalogueDraft::load(&mut tx, release)?;
            if draft.source["recordings"]
                .as_array()
                .is_none_or(Vec::is_empty)
            {
                return Err(StorageError::Catalogue);
            }
            tx.batch_execute("SET LOCAL ROLE labelkit_app")?;
            let files = tx
                .query(include_str!("candidates.sql"), &[&release])?
                .into_iter()
                .map(|row| {
                    Ok(serde_json::json!({
                        "id":row.try_get::<_,String>(0)?,
                        "desktop":row.try_get::<_,Option<String>>(1)?,
                        "owner":row.try_get::<_,Option<String>>(2)?,
                        "recording":row.try_get::<_,Option<String>>(3)?,
                        "format":row.try_get::<_,String>(4)?,
                        "size":row.try_get::<_,i64>(5)?,
                        "digest":row.try_get::<_,String>(6)?
                    }))
                })
                .collect::<Result<Vec<_>, postgres::Error>>()?;
            Ok(OwnerPage {
                token: token(&mut tx)?,
                stage: Stage::Choose(draft, facts, files),
            })
        })
    }
}

fn take(fields: &mut BTreeMap<String, String>, name: &str) -> Result<String, StorageError> {
    fields.remove(name).ok_or(StorageError::Catalogue)
}

fn select(
    tx: &mut Transaction<'_>,
    draft: CatalogueDraft,
    facts: DeliveryFacts,
    files: &[Value],
    mut fields: BTreeMap<String, String>,
) -> Result<Stage, StorageError> {
    if CatalogueDraft::load(tx, &draft.release)? != draft {
        return Err(StorageError::Catalogue);
    }
    let mut pick = |name: &str| {
        let index = take(&mut fields, name)?
            .parse::<usize>()
            .map_err(|_| StorageError::Catalogue)?;
        files.get(index).cloned().ok_or(StorageError::Catalogue)
    };
    let cover = pick("cover")?;
    let mut choices = MediaSelection {
        desktop_release: required(&cover["desktop"])?.into(),
        cover: required(&cover["id"])?.into(),
        masters: BTreeMap::new(),
    };
    let mut expected = Vec::new();
    for row in draft.source["recordings"]
        .as_array()
        .ok_or(StorageError::Catalogue)?
    {
        let recording = required(&row["id"])?;
        let mut file = pick(recording)?;
        let id = required(&file["id"])?.to_owned();
        let master = if file["desktop"].is_null() {
            MasterSelection::Web { id }
        } else {
            file["recording"] = recording.into();
            MasterSelection::Desktop {
                id,
                owner: required(&file["owner"])?.into(),
            }
        };
        choices.masters.insert(recording.into(), master);
        expected.push(file);
    }
    expected.push(cover);
    if !fields.is_empty() {
        return Err(StorageError::Catalogue);
    }
    let selected = CatalogueDraft::select(tx, &draft.release, &choices)?;
    let mut original = draft.source;
    original["media"] = Value::Array(expected);
    original["selection"] = selected.source["selection"].clone();
    if selected.source != original
        || selected.latest != draft.latest
        || selected.actor != draft.actor
        || selected.tenant != draft.tenant
    {
        return Err(StorageError::Catalogue);
    }
    facts.complete(selected.source.clone(), &selected.tenant)?;
    let version = selected.approval_version(&facts)?;
    Ok(Stage::Approve(selected, facts, version))
}

impl OwnerPage {
    pub fn job(&self) -> Option<&JobId> {
        match &self.stage {
            Stage::Queued(job, _) => Some(job),
            _ => None,
        }
    }

    pub fn submit(
        self,
        host: &mut TestHost<'_>,
        cookie: &str,
        pairs: Vec<(String, String)>,
        now: SystemTime,
    ) -> Result<Self, StorageError> {
        let count = pairs.len();
        let mut fields: BTreeMap<_, _> = pairs.into_iter().collect();
        if fields.len() != count || take(&mut fields, "page")? != self.token {
            return Err(StorageError::Catalogue);
        }
        match self.stage {
            Stage::Change(change) if fields.len() == 1 => {
                if fields.get("cancel").is_some_and(|v| v == "1") {
                    return Ok(Self {
                        token: String::new(),
                        stage: Stage::Cancelled,
                    });
                }
                if take(&mut fields, "confirm")? != change.confirmation() {
                    return Err(StorageError::Catalogue);
                }
                let version = change.release.version;
                let id = host.authenticated(cookie, |tx| change.enqueue(tx, now))?;
                Ok(Self {
                    token: String::new(),
                    stage: Stage::Queued(id, version),
                })
            }
            Stage::Choose(draft, facts, files) => host.authenticated(cookie, |mut tx| {
                Ok(Self {
                    token: token(&mut tx)?,
                    stage: select(&mut tx, draft, facts, &files, fields)?,
                })
            }),
            Stage::Approve(draft, facts, version)
                if fields.len() == 1 && take(&mut fields, "approve")? == version.to_string() =>
            {
                let next = host.authenticated(cookie, |mut tx| {
                    let next = token(&mut tx)?;
                    draft.approve(tx, &facts)?;
                    Ok(next)
                })?;
                let review = host.review(cookie, &draft.release)?;
                let (approved, source, approved_facts) = review.inputs();
                if review.0.actor != draft.actor
                    || approved != version
                    || source != &draft.source
                    || approved_facts != &facts
                {
                    return Err(StorageError::Catalogue);
                }
                Ok(Self {
                    token: next,
                    stage: Stage::Confirm(review),
                })
            }
            Stage::Confirm(review)
                if fields.len() == 1
                    && take(&mut fields, "confirm")? == review.inputs().0.to_string() =>
            {
                let version = review.inputs().0;
                let id = host.confirm_test_enqueue(cookie, &review, version, now)?;
                Ok(Self {
                    token: String::new(),
                    stage: Stage::Queued(id, version),
                })
            }
            _ => Err(StorageError::Catalogue),
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn text(v: &Value) -> String {
    escape(v.as_str().unwrap_or_default())
}

fn files_html(files: &[Value], recording: Option<&str>, choosing: bool) -> String {
    let mut html = String::new();
    let name = recording.unwrap_or("cover");
    for (i, file) in files.iter().enumerate() {
        let web = file["recording"].as_str();
        let show = if choosing {
            if recording.is_none() {
                file["format"] != "wav"
            } else {
                file["format"] == "wav" && (web.is_none() || web == recording)
            }
        } else {
            web == recording
        };
        if !show {
            continue;
        }
        let origin = if file["desktop"].is_null() {
            "Web".to_string()
        } else {
            format!(
                "Desktop release {}<br>Desktop owner {}",
                text(&file["desktop"]),
                text(&file["owner"])
            )
        };
        let input = if choosing {
            format!(
                r#"<input type="radio" name="{}" value="{i}" required> "#,
                escape(name)
            )
        } else {
            String::new()
        };
        html += &format!(
            "<label>{input}<b>Verified {} · {} bytes</b><br>{origin}<br>File {}<br><code>SHA-256 {}</code></label>",
            text(&file["format"]).to_uppercase(),
            file["size"].as_u64().unwrap_or_default(),
            text(&file["id"]),
            text(&file["digest"])
        );
    }
    if html.is_empty() {
        html.push_str(
            "<strong>No verified file available. Finish verification and restart.</strong>",
        )
    }
    html
}

impl OwnerPage {
    pub fn html(&self) -> String {
        include_str!("owner_page.html").replace("<!-- content -->", &self.content())
    }

    fn content(&self) -> String {
        let mut html = String::new();
        let (source, facts, version, action, files) = match &self.stage {
            Stage::Change(change) => return change.html(&self.token),
            Stage::Cancelled => return "<h1>Test cancelled</h1>".into(),
            Stage::Queued(job, version) => {
                return format!(
                    "<h1>Test queued</h1><p>Version {version} · Job {}</p>",
                    job.0
                );
            }
            Stage::Choose(d, f, files) => (
                &d.source,
                f,
                d.latest.as_ref().map_or(0, |a| a.version),
                "choose",
                files.as_slice(),
            ),
            Stage::Approve(d, f, v) => (
                &d.source,
                f,
                *v,
                "approve",
                d.source["media"].as_array().unwrap().as_slice(),
            ),
            Stage::Confirm(r) => {
                let (v, s, f) = r.inputs();
                (
                    s,
                    f,
                    v,
                    "confirm",
                    s["media"].as_array().unwrap().as_slice(),
                )
            }
        };
        let choosing = action == "choose";
        let heading = match action {
            "choose" if version == 0 => "Choose files · No previous approval".into(),
            "choose" => format!("Choose files · Last approval v{version}"),
            "approve" => format!("Review version {version}"),
            _ => format!("Approved version {version}"),
        };
        let r = &source["release"];
        html += &format!(
            r#"<h1>{}</h1><p>{} · {} · UPC {}<br>Web release {}</p><h2>{heading}</h2><form method="post"><input type="hidden" name="page" value="{}">"#,
            text(&r["title"]),
            text(&r["versionTitle"]),
            text(&source["label"]["name"]),
            text(&r["upc"]),
            text(&r["id"]),
            self.token
        );
        if choosing {
            html += "<p>Choose artwork and one master per recording. All desktop files must share the artwork’s desktop release ID. Check each desktop owner ID against your local catalogue.</p>"
        }
        html += &format!(
            "<fieldset><legend>Artwork</legend>{}</fieldset>",
            files_html(files, None, choosing)
        );
        for row in source["recordings"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            let tracks = source["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|t| t["recordingId"] == id)
                .map(|t| {
                    format!(
                        "Disc {} · Track {}",
                        t["disc"].as_u64().unwrap_or_default(),
                        t["position"].as_u64().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            html += &format!(
                "<fieldset><legend>{tracks} · {}</legend>{} · ISRC {}<br>Web recording {}<h3>Master</h3>{}</fieldset>",
                text(&row["title"]),
                text(&row["versionTitle"]),
                text(&row["isrc"]),
                escape(id),
                files_html(files, Some(id), choosing)
            );
        }
        if choosing {
            html += "<button>Review selection</button>";
        } else {
            let verb = if action == "approve" {
                "Approve these files and metadata for"
            } else {
                "Queue a fake test delivery for"
            };
            html += &format!(
                r#"<details><summary>Delivery metadata</summary><pre>{}</pre></details><label><input type="checkbox" name="{action}" value="{version}" required> {verb} version {version}</label><button>{verb} version {version}</button>"#,
                escape(&serde_json::to_string_pretty(facts).unwrap())
            );
        }
        html + "</form>"
    }
}

impl TestHost<'_> {
    /// Fresh, read-only view over the disposable fake partner queue. A changed
    /// catalogue must not hide earlier approved versions or relabel their jobs.
    pub fn test_status(&mut self, cookie: &str, release: &str) -> Result<String, StorageError> {
        self.authenticated(cookie, |mut tx| {
            let draft = CatalogueDraft::load(&mut tx, release)?;
            let mut latest = BTreeMap::new();
            let mut history = String::new();
            // Only jobs for approved catalogue versions. The newest job for
            // each store wins, including same-version takedowns and retries.
            for row in tx.query(
                "SELECT j.payload FROM delivery.jobs j
                 JOIN delivery.versions v ON v.tenant::text=j.tenant AND v.release::text=j.release
                   AND v.version::text=j.payload #>> '{submission,version}'
                 WHERE j.tenant=$1 AND j.release=$2 ORDER BY j.id DESC",
                &[&draft.tenant, &draft.release],
            )? {
                let job = row.try_get::<_, Json<crate::Job>>(0)?.0;
                for (store, status) in job.store_statuses() {
                    let item = status_item(&store, &status, job.id);
                    history.push_str(&item);
                    latest.entry(store).or_insert(item);
                }
            }
            let mut html = format!(
                "<h1>Test store status</h1><p>{} · {}</p>",
                text(&draft.source["release"]["title"]),
                draft.release
            );
            if latest.is_empty() {
                html.push_str("<p>No test deliveries queued.</p>");
            } else {
                html.push_str("<h2>Latest test per store</h2><ul>");
                for item in latest.values() {
                    html.push_str(item);
                }
                html.push_str("</ul><details><summary>Test delivery history</summary><ol>");
                html.push_str(&history);
                html.push_str("</ol></details>");
            }
            Ok(include_str!("owner_page.html").replace("<!-- content -->", &html))
        })
    }
}

fn status_item(store: &StoreId, status: &crate::StoreStatus, job: JobId) -> String {
    use crate::StoreState;
    let action = match status.action {
        Action::NewRelease => "New release",
        Action::Update => "Update",
        Action::Takedown => "Takedown",
    };
    // Never render partner diagnostics, references, asset paths or ERNs.
    let state = match status.state {
        StoreState::Queued => "Queued",
        StoreState::Submitted => "Awaiting store report",
        StoreState::Unconfirmed => "Submission uncertain · Verify before retrying",
        StoreState::Live => "Simulated live",
        StoreState::TakenDown => "Simulated removal",
        StoreState::Rejected(_) => "Rejected",
        StoreState::Stalled(_) => "Stalled",
    };
    format!(
        "<li><b>{}</b> · Version {} · {action} · Job {} · {state}</li>",
        escape(&store.0),
        status.version,
        job.0
    )
}
