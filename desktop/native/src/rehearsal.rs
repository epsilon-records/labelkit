//! Debug-only process harness. The regular command worker is never started.
use super::*;
use crate::auth::{Client, Session, Store};

fn root() -> PathBuf {
    let id = std::env::var("LABELKIT_TEST_ID").expect("Missing rehearsal ID");
    let id = uuid::Uuid::parse_str(&id).expect("Invalid rehearsal ID");
    std::env::temp_dir().join(format!("labelkit-rehearsal-{id}"))
}

#[cfg(target_os = "macos")]
fn store() -> keyring::Entry {
    let service = format!(
        "co.labelkit.test.{}",
        root().file_name().unwrap().to_string_lossy()
    );
    let entry = keyring::Entry::new(&service, "session").unwrap();
    let credential = entry
        .get_credential()
        .downcast_ref::<keyring::macos::MacCredential>()
        .expect("Expected the Apple Keychain backend");
    assert_eq!(credential.service, service);
    assert_eq!(credential.account, "session");
    entry
}

// Non-Apple hosts can exercise the process and SQLite paths without a secret service.
#[cfg(not(target_os = "macos"))]
fn store() -> impl Store {
    struct FileStore(PathBuf);
    impl Store for FileStore {
        fn load(&self) -> Option<Session> {
            serde_json::from_slice(&std::fs::read(&self.0).ok()?).ok()
        }
        fn save(&self, s: &Session) -> CmdResult<()> {
            std::fs::write(&self.0, serde_json::to_vec(s).map_err(err)?).map_err(err)
        }
        fn clear(&self) -> CmdResult<()> {
            if self.0.exists() {
                std::fs::remove_file(&self.0).map_err(err)?
            }
            Ok(())
        }
    }
    FileStore(root().join("fake-session"))
}

// A digest lets another process prove it loaded the exact token pair without
// copying the disposable secrets to the profile or logging their values.
fn fingerprint(session: &Session) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(serde_json::to_vec(session).unwrap()).to_vec()
}

pub(super) fn initialize() -> CmdResult<()> {
    let dir = root();
    let phase = std::env::var("LABELKIT_TEST_PHASE").map_err(err)?;
    if phase == "seed" {
        profile::private_dir(&dir)?;
        profile::private_dir(&dir.join("legacy"))?;
        let original = rusqlite::Connection::open(dir.join("legacy/catalogue.db")).map_err(err)?;
        original
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA application_id=17;")
            .map_err(err)?;
        std::fs::write(
            dir.join("legacy/contract-installation"),
            uuid::Uuid::now_v7().to_string(),
        )
        .map_err(err)?;
        std::fs::write(dir.join("legacy/transfers.db"), b"interrupted").map_err(err)?;
    }
    if !dir.is_dir() || dir.is_symlink() {
        return Err("Expected disposable profile".into());
    }
    let account = store();
    let receipt = dir.join("session.sha256");
    if matches!(phase.as_str(), "restore" | "switch" | "inspect" | "window") {
        let mut previous = account
            .load()
            .ok_or("Missing disposable session on relaunch")?;
        assert_eq!(
            fingerprint(&previous),
            std::fs::read(&receipt).map_err(err)?
        );
        // Each separate launch must exercise offline refresh even on slow runners.
        previous.expires_at = crate::auth::now() + 55;
        account.save(&previous)?;
        std::fs::write(&receipt, fingerprint(&previous)).map_err(err)?;
    }
    match phase.as_str() {
        "cleanup" => {
            account.clear()?;
            #[cfg(target_os = "macos")]
            assert!(matches!(
                store().get_password(),
                Err(keyring::Error::NoEntry)
            ));
            assert!(store().load().is_none());
            println!("Disposable session removed");
            std::process::exit(0)
        }
        "seed" | "switch" => {
            if phase == "seed" {
                #[cfg(target_os = "macos")]
                assert!(matches!(
                    account.get_password(),
                    Err(keyring::Error::NoEntry)
                ));
                assert!(account.load().is_none());
            } else {
                assert_eq!(account.load().unwrap().user_id, "seed");
                account.clear()?;
                assert!(store().load().is_none());
            }
            let session = Session {
                email: format!("{phase}@example.invalid"),
                user_id: phase.clone(),
                access_token: uuid::Uuid::now_v7().to_string(),
                refresh_token: uuid::Uuid::now_v7().to_string(),
                expires_at: crate::auth::now() + 55,
            };
            account.save(&session)?;
            std::fs::write(receipt, fingerprint(&session)).map_err(err)?;
        }
        "signed-out" => assert!(account.load().is_none()),
        "restore" | "inspect" | "window" => {}
        _ => return Err("Unknown rehearsal phase".into()),
    }
    let source = dir.join("legacy");
    let target = dir.join("native");
    let prepared = profile::prepare(&source, &target, "rehearsal", true, false);
    if phase == "seed" {
        assert!(prepared.is_err() && !target.exists());
        let reopened = rusqlite::Connection::open_with_flags(
            source.join("catalogue.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(err)?;
        assert_eq!(
            reopened
                .query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))
                .map_err(err)?,
            17
        );
        std::fs::remove_file(source.join("transfers.db")).map_err(err)?;
        drop(labelkit_uploads::Queue::open(&source.join("transfers.db")).map_err(err)?);
        println!("Legacy profile reopened after failed migration");
        std::process::exit(0)
    }
    prepared?;
    let version = |folder: &Path| -> CmdResult<i64> {
        rusqlite::Connection::open_with_flags(
            folder.join("catalogue.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .and_then(|db| db.query_row("PRAGMA user_version", [], |row| row.get(0)))
        .map_err(err)
    };
    assert_eq!(version(&source)?, 0);
    assert!(version(&target)? > 0);
    assert!(target.join("transfers.db").is_file());
    assert_eq!(
        std::fs::read(target.join("contract-installation")).map_err(err)?,
        std::fs::read(source.join("contract-installation")).map_err(err)?
    );
    Ok(())
}

pub(super) fn serve(requests: Receiver<Job>, mut send: impl FnMut(CmdResult<Value>)) {
    let path = root().join("native/catalogue.db");
    let db = std::sync::Arc::new(profile::state(
        path.clone(),
        Catalogue::open(&path, "rehearsal").unwrap(),
    ));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let account = store();
    let offline = Client::new("http://127.0.0.1:9");
    for job in requests {
        let action = job.action;
        let result = match action {
            Action::Session => {
                serde_json::to_value(rt.block_on(auth::current(&account, &offline))).map_err(err)
            }
            Action::Logout => account.clear().map(|_| Value::Null),
            Action::Search | Action::Overview | Action::About => rt.block_on(job.execute(&db)),
            Action::Labels => Err("Offline rehearsal".into()),
            _ => Err("Disabled in the disposable rehearsal".into()),
        };
        eprintln!("Rehearsal {action:?} {}", result.is_ok());
        send(result);
    }
}

// The host must locate and activate the actual platform button. Never dispatch
// a command here. The next step checks the resulting form and account.
pub(super) fn next(s: &Screen) -> Option<&'static str> {
    use Action::*;
    if s.busy || s.smoke {
        return None;
    }
    let phase = std::env::var("LABELKIT_TEST_PHASE").unwrap();
    if !matches!(s.action, Send | Request | Verify) {
        assert!(s.account.contains("Offline"));
        let expected = if phase == "restore" { "seed" } else { "switch" };
        assert!(
            s.account
                .starts_with(&format!("{expected}@example.invalid"))
        );
    }
    match (phase.as_str(), s.action) {
        ("restore", Search) => Some("nav-Import"),
        ("restore", Import) => Some("nav-Create"),
        ("signed-out", Send) => Some("nav-Request"),
        ("signed-out", Request) => Some("nav-Verify"),
        ("switch", Search) => Some("nav-Overview"),
        ("window", Search) => Some("nav-About"),
        ("inspect", Search) => Some("nav-Logout"),
        ("inspect", Logout) => Some("run-Logout"),
        ("window", About) => None,
        ("restore", Create) | ("switch", Overview) | ("inspect", Send) | ("signed-out", Verify) => {
            if phase == "inspect" {
                assert!(
                    store().load().is_none(),
                    "Logout did not clear the disposable session"
                );
            }
            if matches!(s.action, Send | Verify) {
                assert!(!s.signed_in && s.account.is_empty());
            }
            if s.action == Overview {
                assert!(s.message.is_empty());
            }
            eprintln!("Verified native controls {phase}");
            std::process::exit(0)
        }
        _ => panic!("Unexpected rehearsal step {phase} {:?}", s.action),
    }
}
