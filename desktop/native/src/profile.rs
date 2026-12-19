use super::*;
use rusqlite::{Connection, OpenFlags};

pub(super) fn private_dir(path: &Path) -> CmdResult<()> {
    create_dir(path).map_err(err)
}
fn create_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Never migrate the shipping profile in place. Copy SQLite through the backup API
/// so committed WAL pages travel with it. Require a new directory for the snapshot.
fn snapshot(source: &Path, target: &Path) -> CmdResult<()> {
    let source_db = source.join("catalogue.db");
    if !source_db.is_file() {
        return Err("No desktop catalogue found.".into());
    }
    private_dir(target)?;
    for name in ["catalogue.db", "transfers.db"] {
        let path = source.join(name);
        if name == "transfers.db" && !path.try_exists().map_err(err)? {
            continue;
        }
        if !path.symlink_metadata().map_err(err)?.is_file() {
            return Err(format!("Invalid profile file {name}"));
        }
        let db =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        db.backup(
            rusqlite::MAIN_DB,
            target.join(name),
            None::<fn(rusqlite::backup::Progress)>,
        )
        .map_err(err)?;
        let copy = Connection::open(target.join(name)).map_err(err)?;
        let result: String = copy
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(err)?;
        if result != "ok" {
            return Err(format!("Integrity check failed for {name}."));
        }
    }
    let installation = source.join("contract-installation");
    if installation.try_exists().map_err(err)? {
        if !installation.symlink_metadata().map_err(err)?.is_file() {
            return Err("Invalid installation file".into());
        }
        std::fs::copy(installation, target.join("contract-installation")).map_err(err)?;
    }
    std::fs::write(target.join("snapshot.complete"), b"1").map_err(err)
}

// Compare SQLite backup images so committed WAL pages count, while checkpointing
// alone does not look like a catalogue edit. Never copy native edits over legacy.
fn fingerprint(copy: &Path) -> CmdResult<Vec<u8>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut result = Vec::new();
    let mut buffer = [0; 65536];
    for file in ["catalogue.db", "transfers.db", "contract-installation"] {
        let path = copy.join(file);
        if !path.try_exists().map_err(err)? {
            result.push(0);
            continue;
        }
        result.push(1);
        let mut input = std::fs::File::open(path).map_err(err)?;
        let mut sha = Sha256::new();
        loop {
            let read = input.read(&mut buffer).map_err(err)?;
            if read == 0 {
                break;
            }
            sha.update(&buffer[..read]);
        }
        result.extend_from_slice(&sha.finalize());
    }
    Ok(result)
}

fn check_origin(source: &Path, dir: &Path) -> CmdResult<()> {
    let expected = std::fs::read(dir.join("legacy.fingerprint")).map_err(err)?;
    let observed = if source.try_exists().map_err(err)? {
        if source.is_symlink() {
            return Err("Unexpected profile link".into());
        }
        let tmp = tempfile::tempdir_in(dir).map_err(err)?;
        let copy = tmp.path().join("compare");
        snapshot(source, &copy)?;
        fingerprint(&copy)?
    } else {
        Vec::new()
    };
    if expected != observed {
        return Err("The legacy catalogue, installation or queue changed. Keep both profiles and reconcile them before resuming native work.".into());
    }
    Ok(())
}

/// Prepare and upgrade a sibling profile before making it visible to another launch.
pub(super) fn prepare(
    source: &Path,
    dir: &Path,
    author: &str,
    production: bool,
    explicit: bool,
) -> CmdResult<()> {
    #[cfg(unix)]
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    if dir.try_exists().map_err(err)? {
        if explicit
            || dir.is_symlink()
            || !dir.join("snapshot.complete").is_file()
            || (production && !dir.join("catalogue.db").is_file())
        {
            return Err(
                "Existing or incomplete native profile. Inspect it before retrying.".into(),
            );
        }
        if production {
            check_origin(source, dir)?
        }
        return Ok(());
    }
    let stage = tempfile::tempdir_in(dir.parent().ok_or("Missing data directory")?).map_err(err)?;
    let next = stage.path().join("profile");
    if explicit || (production && source.try_exists().map_err(err)?) {
        if source.is_symlink() {
            return Err("Unexpected profile link".into());
        }
        snapshot(source, &next)?;
    } else {
        private_dir(&next)?;
        std::fs::write(next.join("snapshot.complete"), b"1").map_err(err)?;
    }
    if production {
        let origin = if next.join("catalogue.db").is_file() {
            fingerprint(&next)?
        } else {
            Vec::new()
        };
        std::fs::write(next.join("legacy.fingerprint"), origin).map_err(err)?;
    }
    drop(Catalogue::open(&next.join("catalogue.db"), author).map_err(err)?);
    if next.join("transfers.db").try_exists().map_err(err)? {
        drop(labelkit_uploads::Queue::open(&next.join("transfers.db")).map_err(err)?);
    }
    if production {
        check_origin(source, &next)?
    }
    #[cfg(unix)]
    {
        renameat_with(CWD, next, CWD, dir, RenameFlags::NOREPLACE).map_err(err)
    }
    #[cfg(windows)]
    {
        std::fs::rename(next, dir).map_err(err)
    }
}

pub(super) fn root() -> CmdResult<PathBuf> {
    let base = dirs::data_dir().ok_or("Missing application data directory.")?;
    let dir = base.join(if PRODUCTION {
        "co.labelkit.desktop.native"
    } else {
        "co.labelkit.desktop.preview"
    });
    std::fs::create_dir_all(&base).map_err(err)?;
    ensure_directory(&dir)?;
    #[cfg(target_os = "macos")]
    if PRODUCTION {
        updates::restore(&dir).map_err(err)?;
    }
    Ok(dir)
}

fn ensure_directory(path: &Path) -> CmdResult<()> {
    match create_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(err(e)),
    }
    if !path.symlink_metadata().map_err(err)?.is_dir() {
        return Err("Cannot verify the workspace directory.".into());
    }
    Ok(())
}

pub(super) fn account(root: &Path, user: &str) -> CmdResult<AppState> {
    let id = uuid::Uuid::parse_str(user).map_err(|_| "Sign in again to verify your account.")?;
    if id.is_nil() || id.to_string() != user {
        return Err("Invalid account identifier.".into());
    }
    // Older catalogues have no trustworthy account binding. Never award them
    // to the first user who authenticates, even when only one label is present.
    if root.join("catalogue.db").try_exists().map_err(err)?
        || root.join("transfers.db").try_exists().map_err(err)?
        || (PRODUCTION
            && root
                .with_file_name("co.labelkit.desktop")
                .try_exists()
                .map_err(err)?)
        || std::env::args_os().any(|a| a == "--snapshot")
    {
        return Err("Legacy workspace locked. Preserve the original and ask an administrator to verify ownership before recovery.".into());
    }
    let accounts = root.join("accounts");
    ensure_directory(&accounts)?;
    let dir = accounts.join(id.to_string());
    if dir.try_exists().map_err(err)? {
        ensure_directory(&dir)?;
        for name in [
            "catalogue.db",
            "transfers.db",
            "native-resume.db",
            "contract-installation",
            "snapshot.complete",
        ] {
            match dir.join(name).symlink_metadata() {
                Ok(meta) if meta.is_file() => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && name != "catalogue.db" => (),
                _ => return Err("Incomplete workspace. Preserve it for recovery.".into()),
            }
        }
    }
    prepare(&dir, &dir, user, false, false)?;
    let path = dir.join("catalogue.db");
    let catalogue = Catalogue::open(&path, user).map_err(err)?;
    Ok(state(path, catalogue))
}

pub(super) fn state(path: PathBuf, catalogue: Catalogue) -> AppState {
    AppState {
        catalogue: Mutex::new(catalogue),
        path,
        approval: Mutex::default(),
        signing: Mutex::default(),
        invitations: Default::default(),
        pending_import: Mutex::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_snapshot_receives_schema_upgrades() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("catalogue.db");
        let preview = dir.path().join("preview");
        let original = Connection::open(&base).unwrap();
        original
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA application_id=17;")
            .unwrap();
        let version = |db: &Connection| {
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap()
        };
        snapshot(dir.path(), &preview).unwrap();
        let copy = preview.join("catalogue.db");
        drop(Catalogue::open(&copy, "upgrade").unwrap());
        let migrated = Connection::open(&copy).unwrap();
        assert!(version(&migrated) > 0);
        assert_eq!(version(&original), 0);
        drop(original);
        let reopened = Connection::open(&base).unwrap();
        assert_eq!(version(&reopened), 0);
        assert_eq!(
            reopened
                .pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))
                .unwrap(),
            17
        );
        drop(reopened);
        drop(Catalogue::open(&base, "rollback").unwrap());
        assert_eq!(
            version(&Connection::open(&base).unwrap()),
            version(&migrated)
        );
    }

    #[test]
    fn snapshot_preserves_wal_queue_and_identity_and_allows_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path();
        let dest = source.join("preview");
        let file = source.join("catalogue.db");
        let original = Catalogue::open(&file, "migration").unwrap();
        let queue = labelkit_uploads::Queue::open(&source.join("transfers.db")).unwrap();
        let id = uuid::Uuid::now_v7().to_string();
        std::fs::write(source.join("contract-installation"), &id).unwrap();
        let db = Connection::open(&file).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA application_id=51;")
            .unwrap();
        snapshot(source, &dest).unwrap();
        assert!(snapshot(source, &dest).is_err());
        assert_eq!(
            std::fs::read_to_string(dest.join("contract-installation")).unwrap(),
            id
        );
        let copy = Connection::open(dest.join("catalogue.db")).unwrap();
        let marker = |db: &Connection| {
            db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(marker(&copy), 51);
        copy.execute_batch("PRAGMA application_id=52").unwrap();
        assert_eq!(marker(&db), 51);
        assert!(dest.join("transfers.db").is_file());
        assert!(labelkit_uploads::Queue::open(&dest.join("transfers.db")).is_ok());
        let preview = Catalogue::open(&dest.join("catalogue.db"), "preview").unwrap();
        assert_eq!(preview.labels().unwrap(), original.labels().unwrap());
        assert_eq!(
            preview.change_count().unwrap(),
            original.change_count().unwrap()
        );
        drop((original, queue, db));
        assert!(Catalogue::open(&file, "rollback").is_ok());
    }
}

#[test]
fn promotion_is_atomic_repeatable_and_keeps_legacy_data() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("legacy");
    let target = root.path().join("native");
    private_dir(&source).unwrap();
    let path = source.join("catalogue.db");
    let old = Connection::open(&path).unwrap();
    old.execute_batch("PRAGMA journal_mode=WAL; PRAGMA application_id=19;")
        .unwrap();
    std::fs::write(source.join("transfers.db"), b"broken").unwrap();
    assert!(prepare(&source, &target, "migration", true, false).is_err());
    assert!(!target.exists());
    std::fs::remove_file(source.join("transfers.db")).unwrap();
    drop(labelkit_uploads::Queue::open(&source.join("transfers.db")).unwrap());
    prepare(&source, &target, "migration", true, false).unwrap();
    let new = Connection::open(target.join("catalogue.db")).unwrap();
    let value = |db: &Connection, key| {
        db.pragma_query_value(None, key, |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(value(&new, "application_id"), 19);
    assert!(value(&new, "user_version") > 0);
    new.execute_batch("PRAGMA application_id=20;").unwrap();
    prepare(&source, &target, "migration", true, false).unwrap();
    assert_eq!(value(&new, "application_id"), 20);
    assert_eq!(value(&old, "application_id"), 19);
    assert_eq!(value(&old, "user_version"), 0);
    old.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    prepare(&source, &target, "migration", true, false).unwrap();
    old.execute_batch("PRAGMA application_id=21;").unwrap();
    assert!(
        prepare(&source, &target, "migration", true, false)
            .unwrap_err()
            .contains("reconcile")
    );
    assert_eq!(value(&new, "application_id"), 20);
    assert_eq!(value(&old, "application_id"), 21);
    drop(old);
    drop(Catalogue::open(&path, "rollback").unwrap());
}

#[cfg(test)]
mod continuity {
    use super::*;
    use crate::auth::{Client, Session, Store};
    #[derive(Default)]
    struct Account(Mutex<Option<Session>>);
    impl Store for Account {
        fn load(&self) -> Option<Session> {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, s: &Session) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(s.clone());
            Ok(())
        }
        fn clear(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn expired_or_replaced_after_enqueue_never_reaches_screen() {
        for (user, expires_at) in [("a", auth::now() - 1), ("b", auth::now() + 3600)] {
            let store = Account::default();
            let (tx, rx) = mpsc::channel();
            let mut screen = Screen::new();
            screen.replies = Some(rx);
            screen.identity = Some("a".into());
            screen.signed_in = true;
            screen.select(Action::Overview);
            tx.send((
                Some("a".into()),
                Ok(serde_json::json!({"payees":["private"]})),
            ))
            .unwrap();
            store
                .save(&Session {
                    email: "a@example.invalid".into(),
                    user_id: user.into(),
                    expires_at,
                    access_token: String::new(),
                    refresh_token: String::new(),
                })
                .unwrap();
            assert!(poll_from(&mut screen, &store));
            assert!(!screen.signed_in && screen.result.is_null());
            assert_eq!(
                screen.action,
                if user == "a" {
                    Action::Logout
                } else {
                    Action::Send
                }
            );
        }
    }

    #[test]
    fn locked_profile_allows_only_account_recovery() {
        let (sender, jobs) = mpsc::channel();
        let mut screen = Screen::new();
        screen.sender = Some(sender);
        screen.receive(Ok(
            serde_json::json!({"signed_in":false,"locked":"Recovery required"}),
        ));
        assert_eq!(screen.action, Action::Logout);
        assert!(screen.locked && !screen.signed_in);
        screen.submit(Action::Overview);
        assert!(jobs.try_recv().is_err());
        screen.submit(Action::Logout);
        assert_eq!(jobs.try_recv().unwrap().action, Action::Logout);
        screen.receive(Ok(Value::Null));
        assert!(!screen.locked);
    }

    #[tokio::test]
    async fn offline_restart_and_logout_use_only_the_disposable_profile() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("legacy");
        let target = root.path().join("native");
        private_dir(&legacy).unwrap();
        drop(Catalogue::open(&legacy.join("catalogue.db"), "original").unwrap());
        let account = Account::default();
        account
            .save(&Session {
                email: "offline@example.invalid".into(),
                user_id: "offline".into(),
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at: crate::auth::now() + 55,
            })
            .unwrap();
        let client = Client::new("http://127.0.0.1:9");
        for _ in 0..2 {
            prepare(&legacy, &target, "restart", true, false).unwrap();
            let path = target.join("catalogue.db");
            let db = std::sync::Arc::new(state(
                path.clone(),
                Catalogue::open(&path, "restart").unwrap(),
            ));
            let (send, jobs) = mpsc::channel();
            let mut screen = Screen::new();
            screen.smoke = false;
            screen.sender = Some(send);
            let session = crate::auth::current(&account, &client).await;
            screen.receive(Ok(serde_json::to_value(session).unwrap()));
            assert!(screen.signed_in && screen.account.contains("Offline"));
            let job = jobs.try_recv().unwrap();
            assert_eq!(job.action, Action::Search);
            screen.receive(job.execute(&db).await);
            assert!(screen.result.is_array());
        }
        account.clear().unwrap();
        assert!(!crate::auth::current(&account, &client).await.signed_in);
        std::fs::write(
            legacy.join("contract-installation"),
            uuid::Uuid::now_v7().to_string(),
        )
        .unwrap();
        assert!(prepare(&legacy, &target, "restart", true, false).is_err());
    }
}

#[tokio::test]
async fn disjoint_profiles_survive_relaunch_and_never_adopt_unbound_data() {
    let dir = tempfile::tempdir().unwrap();
    let a = uuid::Uuid::now_v7().to_string();
    let b = uuid::Uuid::now_v7().to_string();
    let root = dir.path();
    assert!(account(root, "../bad").is_err());
    for id in [&a, &b] {
        let db = account(root, id).unwrap();
        assert!(list_releases(&db, String::new()).await.unwrap().is_empty());
        assert!(
            serde_json::to_value(royalty_overview(&db).await.unwrap()).unwrap()["payees"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        payee_add(&db, id.to_string()).await.unwrap();
        with(&db, |c| c.ensure_label(id)).unwrap();
        std::fs::write(db.path.with_file_name("contract-installation"), id).unwrap();
    }
    for (id, other) in [(&a, &b), (&b, &a)] {
        let db = account(root, id).unwrap();
        let data = serde_json::to_string(&(
            info(&db).await.unwrap(),
            royalty_overview(&db).await.unwrap(),
        ))
        .unwrap();
        assert!(data.contains(id.as_str()) && !data.contains(other.as_str()));
        assert_eq!(
            std::fs::read_to_string(db.path.with_file_name("contract-installation")).unwrap(),
            *id
        );
        assert!(db.pending_import.lock().unwrap().is_none());
    }
    let old = root.join("catalogue.db");
    std::fs::write(&old, b"unverified").unwrap();
    assert!(account(root, &a).is_err() && account(root, &b).is_err());
    assert_eq!(std::fs::read(old).unwrap(), b"unverified");
}
