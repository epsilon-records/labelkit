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
    keyring::Entry::new(&service, "session").unwrap()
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
        drop(Catalogue::open(&dir.join("legacy/catalogue.db"), "migration").map_err(err)?);
        std::fs::write(dir.join("legacy/transfers.db"), b"interrupted").map_err(err)?;
    }
    if !dir.is_dir() || dir.is_symlink() {
        return Err("Expected disposable profile".into());
    }
    let account = store();
    let receipt = dir.join("session.sha256");
    if matches!(phase.as_str(), "restore" | "switch" | "inspect" | "window") {
        let previous = account
            .load()
            .ok_or("Missing disposable session on relaunch")?;
        assert_eq!(
            fingerprint(&previous),
            std::fs::read(&receipt).map_err(err)?
        );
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
                expires_at: 1,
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
        drop(Catalogue::open(&source.join("catalogue.db"), "fallback").map_err(err)?);
        std::fs::remove_file(source.join("transfers.db")).map_err(err)?;
        println!("Legacy profile reopened after failed migration");
        std::process::exit(0)
    }
    prepared?;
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
    if s.action != Send {
        assert!(s.account.contains("Offline"));
        let expected = if phase == "restore" { "seed" } else { "switch" };
        assert!(
            s.account
                .starts_with(&format!("{expected}@example.invalid"))
        );
    }
    match (phase.as_str(), s.action) {
        ("restore", Search) => Some("nav-Create"),
        ("switch", Search) => Some("nav-Overview"),
        ("window", Search) => Some("nav-About"),
        ("inspect", Search) => Some("nav-Logout"),
        ("inspect", Logout) => Some("run-Logout"),
        ("window", About) => None,
        ("restore", Create) | ("switch", Overview) | ("inspect" | "signed-out", Send) => {
            if s.action == Send {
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
