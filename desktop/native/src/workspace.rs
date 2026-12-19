//! One set of pending reviews, media, listeners and jobs per authenticated workspace.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

struct Workspace {
    user: String,
    db: Arc<AppState>,
    resume: UnboundedSender<Option<String>>,
    worker: JoinHandle<()>,
    monitor: JoinHandle<()>,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.monitor.abort();
        self.worker.abort();
        self.db.invitations.clear();
    }
}

fn matches_user(store: &impl auth::Store, user: &str) -> bool {
    auth::checked_user(store).is_ok_and(|id| id == user)
}

impl Workspace {
    async fn open(root: &Path, answer: &Value, revoked: Arc<AtomicBool>) -> CmdResult<Self> {
        let user = string(answer, "user_id");
        if !matches_user(&auth::Keychain, &user) {
            return Err("Check your account again.".into());
        }
        let db = Arc::new(profile::account(root, &user)?);
        let (resume, commands) = tokio::sync::mpsc::unbounded_channel();
        let worker =
            tokio::spawn(auth::WORKSPACE.scope(user.clone(), transfers::run(db.clone(), commands)));
        let monitored = user.clone();
        let abort = worker.abort_handle();
        let invites = db.clone();
        let monitor = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if !matches_user(&auth::Keychain, &monitored) {
                    revoked.store(true, Ordering::Release);
                    abort.abort();
                    invites.invitations.clear();
                    break;
                }
            }
        });
        let active = Self {
            user,
            db,
            resume,
            worker,
            monitor,
        };
        // An unavailable transfer journal must not grant access or auto-resume.
        if auth::WORKSPACE
            .scope(
                active.user.clone(),
                transfers::dispatch(&active.db, &active.resume, Action::Session, None, answer),
            )
            .await
            .is_err()
        {
            eprintln!("Transfer recovery suspended.");
        }
        Ok(active)
    }

    async fn execute(&self, job: Job) -> CmdResult<Value> {
        let action = job.action;
        let transfer =
            matches!(action, Action::Resume | Action::Stop).then(|| job.fields[0].clone());
        let answer = job.execute(&self.db).await?;
        auth::checked_user(&auth::Keychain)?;
        transfers::dispatch(&self.db, &self.resume, action, transfer, &answer).await?;
        Ok(answer)
    }
}

pub(super) fn serve(
    requests: Receiver<Job>,
    reply: &Sender<Reply>,
    revoked: Arc<AtomicBool>,
    smoke: bool,
    mut identity: Option<String>,
) -> CmdResult<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(err)?;
    // Sign-in and smoke checks never touch the user's catalogue.
    let scratch = Arc::new(profile::state(
        PathBuf::new(),
        Catalogue::open_in_memory("session").map_err(err)?,
    ));
    if smoke {
        rt.block_on(info(&scratch))?;
        let _ = reply.send((None, Ok(Value::Null)));
        return Ok(());
    }
    let root = profile::root()?;
    if PRODUCTION {
        let lock = root.join("update.lock");
        rt.spawn(async move {
            if let Err(e) = updates::check(lock).await {
                eprintln!("Native update skipped: {e}");
            }
        });
    }
    let mut active: Option<Workspace> = None;

    for job in requests {
        use Action::*;
        let action = job.action;
        // This includes Logout: a stale window cannot clear the replacement
        // account's credentials, even between two idle monitor ticks.
        if revoked.load(Ordering::Acquire)
            || identity.as_ref().is_some_and(|user| {
                if matches!(action, Session | Logout) {
                    auth::stored_user(&auth::Keychain).as_ref() != Ok(user)
                } else {
                    !matches_user(&auth::Keychain, user)
                }
            })
        {
            revoked.store(true, Ordering::Release);
            break;
        }
        let result = match action {
            Session | Verify | Logout => {
                let previous = identity.take();
                drop(active.take());
                let response = match (action, previous) {
                    (Logout, Some(user)) => {
                        let outcome =
                            rt.block_on(auth::WORKSPACE.scope(user.clone(), job.execute(&scratch)));
                        if outcome.is_ok() {
                            transfers::signed_out(&root, &user)?;
                        } else if matches_user(&auth::Keychain, &user) {
                            identity = Some(user);
                        }
                        outcome
                    }
                    (Session, Some(user)) => {
                        rt.block_on(auth::WORKSPACE.scope(user, job.execute(&scratch)))
                    }
                    (Logout, None) => Err("Check your account before signing out.".into()),
                    _ => rt.block_on(job.execute(&scratch)),
                };
                response.and_then(|mut answer| {
                    if answer["signed_in"] == true {
                        identity = Some(string(&answer, "user_id"));
                        match rt.block_on(Workspace::open(&root, &answer, revoked.clone())) {
                            Ok(space) => active = Some(space),
                            Err(message) => {
                                answer["signed_in"] = Value::Bool(false);
                                answer["locked"] = Value::String(message);
                            }
                        }
                    }
                    if answer["signed_in"] == false
                        && answer["offline"] == true
                        && answer["user_id"].is_string()
                    {
                        identity = Some(string(&answer, "user_id"));
                        answer["locked"] = Value::String("Session expired. Check your session online or sign out to remove the saved credential.".into());
                    }
                    Ok(answer)
                })
            }
            Send | Request if identity.is_none() => rt.block_on(job.execute(&scratch)),
            _ => {
                let Some(space) = active.as_ref() else {
                    revoked.store(true, Ordering::Release);
                    break;
                };
                rt.block_on(auth::WORKSPACE.scope(space.user.clone(), space.execute(job)))
            }
        };
        if identity.as_ref().is_some_and(|user| {
            if active.is_none() {
                auth::stored_user(&auth::Keychain).as_ref() != Ok(user)
            } else {
                !matches_user(&auth::Keychain, user)
            }
        }) {
            revoked.store(true, Ordering::Release);
            break;
        }
        if revoked.load(Ordering::Acquire) || reply.send((identity.clone(), result)).is_err() {
            break;
        }
    }
    Ok(())
}
