//! Copied jobs stay paused until the user explicitly resumes one. Never replay
//! every transfer in a snapshot just because the user opened the preview.
use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) fn delay(status: &str) -> Option<Duration> {
    match status {
        "queued" | "uploading" => Some(Duration::from_millis(100)),
        "verifying" => Some(Duration::from_secs(3)),
        "retrying" | "full" | "cancelling" => Some(Duration::from_secs(10)),
        _ => None,
    }
}

// Keep explicit opt-ins outside the copied queue. A new snapshot starts paused.
// Intersect them with the current account's visible jobs on every restart.
fn journal(path: &Path) -> CmdResult<rusqlite::Connection> {
    let db = rusqlite::Connection::open(path.with_file_name("native-resume.db")).map_err(err)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS resume(id TEXT PRIMARY KEY)")
        .map_err(err)?;
    Ok(db)
}

fn remember(path: &Path, id: &str) -> CmdResult<()> {
    journal(path)?
        .execute("INSERT OR IGNORE INTO resume VALUES(?)", [id])
        .map_err(err)?;
    Ok(())
}

fn forget(path: &Path, id: Option<&str>) -> CmdResult<()> {
    journal(path)?
        .execute("DELETE FROM resume WHERE ?1 IS NULL OR id=?1", [id])
        .map_err(err)?;
    Ok(())
}

fn pending(path: &Path, list: &[labelkit_uploads::Progress]) -> CmdResult<Vec<String>> {
    let db = journal(path)?;
    let mut ids = Vec::new();
    for row in list {
        if delay(&row.status).is_some()
            && db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM resume WHERE id=?)",
                    [&row.id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(err)?
        {
            ids.push(row.id.clone());
        }
    }
    Ok(ids)
}

pub(super) fn signed_out(root: &Path, user: &str) -> CmdResult<()> {
    // Cleanup also works after offline expiry, without reopening the catalogue.
    let Ok(id) = uuid::Uuid::parse_str(user) else {
        return Ok(());
    };
    if id.to_string() != user || id.is_nil() {
        return Ok(());
    }
    let accounts = root.join("accounts");
    let dir = accounts.join(user);
    let journal = dir.join("native-resume.db");
    for path in [&accounts, &dir, &journal] {
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(meta)
                if (path == &journal && meta.is_file()) || (path != &journal && meta.is_dir()) =>
            {
                ()
            }
            _ => return Err("Signed out. The transfer journal needs inspection.".into()),
        }
    }
    forget(&journal, None)
}

pub(super) async fn dispatch(
    db: &AppState,
    sender: &tokio::sync::mpsc::UnboundedSender<Option<String>>,
    action: Action,
    transfer: Option<String>,
    answer: &Value,
) -> CmdResult<()> {
    let send = |id| {
        sender
            .send(id)
            .map_err(|_| "Restart LabelKit to resume transfers.".to_owned())
    };
    if let Some(id) = transfer {
        remember(&db.path, &id)?;
        send(Some(id))?;
    } else if action == Action::Logout || (action == Action::Session && answer["signed_in"] != true)
    {
        send(None)?;
        forget(&db.path, None)?;
    } else if matches!(action, Action::Session | Action::Verify) && answer["signed_in"] == true {
        send(None)?;
        if db.path.with_file_name("native-resume.db").exists() {
            for id in pending(&db.path, &uploads::upload_list(db).await?)? {
                send(Some(id))?
            }
        }
    }
    Ok(())
}

pub(super) async fn run(db: Arc<AppState>, mut commands: UnboundedReceiver<Option<String>>) {
    let mut active = BTreeMap::<String, Instant>::new();
    loop {
        let next = active
            .iter()
            .min_by_key(|(_, time)| **time)
            .map(|(id, time)| (id.clone(), *time));
        let wait = next
            .as_ref()
            .map(|(_, time)| time.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(60));
        tokio::select! {
            command=commands.recv()=>match command {
                Some(Some(id))=>{active.insert(id,Instant::now());},
                Some(None)=>active.clear(),
                None=>return,
            },
            _=tokio::time::sleep(wait)=>{
                let Some((id,_))=next else {continue;};
                active.remove(&id);
                let Ok(list)=uploads::upload_list(&db).await else {active.insert(id,Instant::now()+Duration::from_secs(30)); continue;};
                let Some(row)=list.into_iter().find(|r| r.id==id) else {continue;};
                let Some(mut wait)=delay(&row.status) else {let _=forget(&db.path,Some(&id));continue;};
                if uploads::upload_step(&db,id.clone()).await.is_err() {wait=Duration::from_secs(30);}
                active.insert(id,Instant::now()+wait);
            }
        }
    }
}

#[test]
fn stops_on_terminal_or_unknown_states() {
    for status in [
        "ready",
        "denied",
        "cancelled",
        "expired",
        "changed",
        "unknown",
    ] {
        assert_eq!(delay(status), None);
    }
    assert!(delay("retrying") > delay("uploading"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use labelkit_uploads::{Queue, Source};
    use sha2::{Digest, Sha256};
    #[test]
    fn copied_jobs_wait_for_consent_and_restart_only_for_the_same_account() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("catalogue.db");
        let queue = root.path().join("transfers.db");
        let path = root.path().join("transfer");
        let bytes = b"disposable transfer bytes";
        std::fs::write(&path, bytes).unwrap();
        let q = Queue::open(&queue).unwrap();
        q.enqueue(
            "one",
            Source {
                release: uuid::Uuid::now_v7().to_string(),
                owner: String::new(),
                format: "WAV".into(),
                bytes: bytes.len() as u64,
                digest: Sha256::digest(bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                path: path.to_str().unwrap().into(),
                title: String::new(),
                org: String::new(),
                asset: String::new(),
            },
        )
        .unwrap();
        let list = q.list("one").unwrap();
        assert!(pending(&db, &list).unwrap().is_empty());
        let id = list[0].id.clone();
        remember(&db, &id).unwrap();
        drop(q);
        let q = Queue::open(&queue).unwrap();
        assert!(pending(&db, &q.list("two").unwrap()).unwrap().is_empty());
        assert_eq!(pending(&db, &q.list("one").unwrap()).unwrap(), [id.clone()]);
        q.cancel("one", &id).unwrap();
        assert_eq!(q.list("one").unwrap()[0].status, "cancelling");
        assert_eq!(pending(&db, &q.list("one").unwrap()).unwrap(), [id]);
        forget(&db, None).unwrap();
        assert!(pending(&db, &q.list("one").unwrap()).unwrap().is_empty());
    }
}
