//! Sign-in (decision 0068): LabelKit accounts live in Supabase Auth. People sign in with their
//! email and the 6-digit code it sends; nobody gets an account by signing in, because LabelKit is
//! invite only. "Create account" records an access request instead.
//!
//! The session is kept in the system keychain, so the app opens offline once someone has signed in
//! on this computer. Only Supabase's publishable key is in the app; it is meant for clients.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{CmdResult, err};

pub(crate) const SUPABASE_URL: &str = "https://efalpthvvmvpaikuxymd.supabase.co";
pub(crate) const PUBLISHABLE_KEY: &str = "sb_publishable_Kho0UjxPnJe5uDk128oMMA_JMewD0NE";
// The uploader and Promote can refresh concurrently. Serialize rotation with
// sign-out so an older response cannot restore a session after it was cleared.
static SESSION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
// Preview sessions cannot rotate or clear the shipping app's refresh token.
const KEYCHAIN_SERVICE: &str = if crate::native::PRODUCTION {
    "co.labelkit.desktop"
} else {
    "co.labelkit.desktop.preview"
};
const KEYCHAIN_ACCOUNT: &str = "session";

/// What the app keeps between launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub email: String,
    pub user_id: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
}

/// What the screen needs to know.
#[derive(Debug, Clone, Serialize)]
pub struct AuthState {
    pub user_id: Option<String>,
    pub signed_in: bool,
    pub email: Option<String>,
    /// Signed in from the stored session without reaching Supabase.
    pub offline: bool,
}

/// Where the session is kept. The keychain in the app; memory in tests.
pub trait Store: Send + Sync {
    fn load(&self) -> Option<Session>;
    fn save(&self, s: &Session) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
    fn writer_lock(&self) -> CmdResult<Option<std::fs::File>> {
        Ok(None)
    }
    fn commit(&self, expected: Option<&Session>, replacement: Option<&Session>) -> CmdResult<()> {
        let _lock = self.writer_lock()?;
        if self.load().as_ref() != expected {
            return Err("The session changed. Check your account again.".into());
        }
        match replacement {
            Some(next) => self.save(next),
            None => self.clear(),
        }
    }
}

pub struct Keychain;

impl Keychain {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(err)
    }
}

impl Store for Keychain {
    fn writer_lock(&self) -> CmdResult<Option<std::fs::File>> {
        let path = dirs::data_dir()
            .ok_or("Missing application data directory.")?
            .join(KEYCHAIN_SERVICE)
            .join("credential.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(err)?;
        file.lock().map_err(err)?;
        Ok(Some(file))
    }
    fn load(&self) -> Option<Session> {
        Self::entry().ok()?.load()
    }
    fn save(&self, s: &Session) -> Result<(), String> {
        Self::entry()?.save(s)
    }
    fn clear(&self) -> Result<(), String> {
        Self::entry()?.clear()
    }
}

impl Store for keyring::Entry {
    fn load(&self) -> Option<Session> {
        let secret = self.get_password().ok()?;
        serde_json::from_str(&secret).ok()
    }
    fn save(&self, s: &Session) -> Result<(), String> {
        let json = serde_json::to_string(s).map_err(err)?;
        self.set_password(&json).map_err(err)
    }
    fn clear(&self) -> Result<(), String> {
        match self.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(err(e)),
        }
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A refusal people can act on, from Supabase's error body.
fn refusal(status: reqwest::StatusCode, body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let code = v["error_code"]
        .as_str()
        .or(v["code"].as_str())
        .unwrap_or("");
    let msg = v["msg"]
        .as_str()
        .or(v["message"].as_str())
        .or(v["error_description"].as_str())
        .unwrap_or("");
    match code {
        "otp_disabled" | "signup_disabled" | "user_not_found" => {
            "There's no LabelKit account for this address yet. Use Create account to ask for access."
                .into()
        }
        "otp_expired" => "That code is wrong or has expired. Check it, or send a new one.".into(),
        "over_email_send_rate_limit" | "over_request_rate_limit" => {
            "Too many attempts. Wait a minute and try again.".into()
        }
        _ if msg.to_lowercase().contains("signups not allowed") => {
            "There's no LabelKit account for this address yet. Use Create account to ask for access."
                .into()
        }
        _ if !msg.is_empty() => msg.to_string(),
        _ => format!("LabelKit couldn't reach its account service ({status})."),
    }
}

fn valid_email(email: &str) -> bool {
    let e = email.trim();
    match e.split_once('@') {
        Some((a, b)) => !a.is_empty() && b.contains('.') && !e.contains(char::is_whitespace),
        None => false,
    }
}

pub struct Client {
    http: reqwest::Client,
    base: String,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(SUPABASE_URL)
    }
}

impl Client {
    pub fn new(base: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("HTTP client"),
            base: base.trim_end_matches('/').to_string(),
        }
    }

    async fn post(&self, path: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
        let res = self
            .http
            .post(format!("{}{path}", self.base))
            .header("apikey", PUBLISHABLE_KEY)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() || e.is_timeout() {
                    "You're offline, or LabelKit's account service can't be reached. Try again when you're online.".to_string()
                } else {
                    err(e)
                }
            })?;
        let status = res.status();
        let text = res.text().await.map_err(err)?;
        if !status.is_success() {
            return Err(refusal(status, &text));
        }
        Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
    }

    /// Email a sign-in code. Refuses an address with no account: signing in never creates one.
    pub async fn send_code(&self, email: &str) -> Result<(), String> {
        let email = email.trim().to_lowercase();
        if !valid_email(&email) {
            return Err("Enter your email address.".into());
        }
        self.post(
            "/auth/v1/otp",
            serde_json::json!({ "email": email, "create_user": false }),
        )
        .await
        .map(|_| ())
    }

    /// Exchange the emailed code for a session.
    pub async fn verify(&self, email: &str, code: &str) -> Result<Session, String> {
        let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
        if code.len() != 6 {
            return Err("Enter the 6-digit code from the email.".into());
        }
        let v = self
            .post(
                "/auth/v1/verify",
                serde_json::json!({ "type": "email", "email": email.trim().to_lowercase(), "token": code }),
            )
            .await?;
        session_from(&v).ok_or_else(|| "The account service sent an unexpected answer.".into())
    }

    /// A new session for a stored one. `Ok(None)` only when Supabase rejects the refresh token;
    /// being offline, a rate limit or a server error is `Err`, and the stored session is kept.
    pub async fn refresh(&self, s: &Session) -> Result<Option<Session>, String> {
        let res = self
            .http
            .post(format!(
                "{}/auth/v1/token?grant_type=refresh_token",
                self.base
            ))
            .header("apikey", PUBLISHABLE_KEY)
            .json(&serde_json::json!({ "refresh_token": s.refresh_token }))
            .send()
            .await
            .map_err(|e| format!("You're offline: {e}"))?;
        let status = res.status();
        let text = res.text().await.map_err(err)?;
        if status.is_success() {
            let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            // A garbled answer is not a rejection: keep the stored session and try again later.
            return session_from(&v)
                .map(Some)
                .ok_or_else(|| "The account service sent an unexpected answer.".into());
        }
        if refresh_rejected(status, &text) {
            return Ok(None);
        }
        Err(refusal(status, &text))
    }

    /// Ask for an account (invite only).
    pub async fn request_access(&self, email: &str, name: &str, label: &str) -> Result<(), String> {
        if !valid_email(email) {
            return Err("Enter your email address.".into());
        }
        if name.trim().is_empty() || label.trim().is_empty() {
            return Err("Enter your name and your label's name.".into());
        }
        self.post(
            "/rest/v1/rpc/request_access",
            serde_json::json!({ "email": email.trim(), "name": name.trim(), "label": label.trim() }),
        )
        .await
        .map(|_| ())
    }
}

/// Whether Supabase says the refresh token itself is no good (revoked, used, expired, or its
/// session or account gone). Only then is the stored session dropped; any other refusal,
/// including a 400 without one of these codes, is treated as temporary.
fn refresh_rejected(status: reqwest::StatusCode, body: &str) -> bool {
    if !matches!(status.as_u16(), 400 | 401 | 403) {
        return false;
    }
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let code = v["error_code"]
        .as_str()
        .or(v["code"].as_str())
        .unwrap_or("");
    matches!(
        code,
        "refresh_token_not_found"
            | "refresh_token_already_used"
            | "session_not_found"
            | "session_expired"
            | "user_not_found"
            | "user_banned"
    ) || v["error"].as_str() == Some("invalid_grant")
}

fn session_from(v: &serde_json::Value) -> Option<Session> {
    let access = v["access_token"].as_str()?;
    let refresh = v["refresh_token"].as_str()?;
    let expires_in = v["expires_in"].as_u64().unwrap_or(3600);
    let expires_at = v["expires_at"].as_u64().unwrap_or(now() + expires_in);
    Some(Session {
        email: v["user"]["email"].as_str().unwrap_or("").to_string(),
        user_id: v["user"]["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())?
            .to_string(),
        access_token: access.to_string(),
        refresh_token: refresh.to_string(),
        expires_at,
    })
}

/// The state at launch: a stored session counts as signed in; an expired one is refreshed when
/// online and kept as it is when offline.
pub async fn current(store: &dyn Store, client: &Client) -> AuthState {
    let Some(s) = store.load().filter(|s| {
        !s.user_id.trim().is_empty()
            && WORKSPACE
                .try_with(|expected| expected == &s.user_id)
                .unwrap_or(true)
    }) else {
        return AuthState {
            signed_in: false,
            user_id: None,
            email: None,
            offline: false,
        };
    };
    if s.expires_at > now() + 60 {
        return AuthState {
            signed_in: true,
            user_id: Some(s.user_id.clone()),
            email: Some(s.email),
            offline: false,
        };
    }
    match client.refresh(&s).await {
        Ok(Some(fresh)) => {
            let email = if fresh.email.is_empty() {
                s.email.clone()
            } else {
                fresh.email.clone()
            };
            if fresh.user_id != s.user_id
                || fresh.expires_at <= now()
                || store
                    .commit(
                        Some(&s),
                        Some(&Session {
                            email: email.clone(),
                            ..fresh
                        }),
                    )
                    .is_err()
            {
                return AuthState {
                    signed_in: false,
                    user_id: None,
                    email: None,
                    offline: false,
                };
            }
            AuthState {
                signed_in: true,
                user_id: Some(s.user_id.clone()),
                email: Some(email),
                offline: false,
            }
        }
        Ok(None) => {
            let _ = store.commit(Some(&s), None);
            AuthState {
                signed_in: false,
                user_id: None,
                email: None,
                offline: false,
            }
        }
        Err(_) if store.load().as_ref() != Some(&s) => AuthState {
            signed_in: false,
            user_id: None,
            email: None,
            offline: false,
        },
        Err(_) if s.expires_at <= now() => AuthState {
            signed_in: false,
            // Only the worker gets the identity needed to discard the expired
            // credential. It must not open a catalogue or expose the email.
            user_id: Some(s.user_id),
            email: None,
            offline: true,
        },
        Err(_) => AuthState {
            signed_in: true,
            user_id: Some(s.user_id.clone()),
            email: Some(s.email),
            offline: true,
        },
    }
}

// All network and owner operations within a job must still belong to its workspace.
tokio::task_local! {pub(crate) static WORKSPACE: String;}

pub(crate) fn checked_user(store: &impl Store) -> CmdResult<String> {
    let user = local_user(store, now())?;
    check_scope(user)
}

// Only for credential refresh or disposal. Never grants local data access.
pub(crate) fn stored_user(store: &impl Store) -> CmdResult<String> {
    let user = store
        .load()
        .filter(|s| !s.user_id.trim().is_empty())
        .ok_or("Missing session.")?
        .user_id;
    check_scope(user)
}

fn check_scope(user: String) -> CmdResult<String> {
    if WORKSPACE
        .try_with(|expected| expected != &user)
        .unwrap_or(false)
    {
        return Err("Workspace changed. Check your session.".into());
    }
    Ok(user)
}

/// The signed-in session with a token good for the next minute, for calls made as the user.
pub(crate) async fn session() -> Result<Session, String> {
    let _guard = SESSION_LOCK.lock().await;
    let expected = stored_user(&Keychain)?;
    let state = WORKSPACE
        .scope(expected.clone(), current(&Keychain, &Client::default()))
        .await;
    if !state.signed_in {
        return Err("Sign in to LabelKit again.".into());
    }
    if state.offline {
        return Err("You're offline. This needs a connection to LabelKit's servers.".into());
    }
    Keychain
        .load()
        .filter(|s| s.user_id == expected && s.expires_at > now())
        .ok_or_else(|| "Sign in to LabelKit again.".to_string())
}

/// Serialize local owner operations with sign-out. Never refresh over the network here.
pub(crate) async fn with_local_user<T>(f: impl FnOnce(&str) -> CmdResult<T>) -> CmdResult<T> {
    let _guard = SESSION_LOCK.lock().await;
    f(&checked_user(&Keychain)?)
}

fn local_user(store: &impl Store, at: u64) -> CmdResult<String> {
    store
        .load()
        .filter(|s| s.expires_at > at && !s.user_id.trim().is_empty())
        .map(|s| s.user_id)
        .ok_or_else(|| "Sign in again to open this workspace.".to_string())
}

// ---- commands

pub async fn auth_state() -> AuthState {
    let _guard = SESSION_LOCK.lock().await;
    current(&Keychain, &Client::default()).await
}

pub async fn auth_send_code(email: String) -> CmdResult<()> {
    Client::default().send_code(&email).await
}

pub async fn auth_verify(email: String, code: String) -> CmdResult<AuthState> {
    let _guard = SESSION_LOCK.lock().await;
    let previous = Keychain.load();
    let mut s = Client::default().verify(&email, &code).await?;
    if s.email.is_empty() {
        s.email = email.trim().to_lowercase();
    }
    Keychain.commit(previous.as_ref(), Some(&s))?;
    Ok(AuthState {
        signed_in: true,
        user_id: Some(s.user_id.clone()),
        email: Some(s.email),
        offline: false,
    })
}

pub async fn auth_sign_out() -> CmdResult<()> {
    let _guard = SESSION_LOCK.lock().await;
    let user = stored_user(&Keychain)?;
    let original = Keychain.load().filter(|s| s.user_id == user);
    if let Some(s) = original.as_ref().filter(|s| s.expires_at > now()) {
        // Best effort: end the session on the server too; signing out works offline.
        let _ = reqwest::Client::new()
            .post(format!("{SUPABASE_URL}/auth/v1/logout"))
            .header("apikey", PUBLISHABLE_KEY)
            .bearer_auth(&s.access_token)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
    }
    if original.is_none() {
        return Err("The session changed. Check your account again.".into());
    }
    Keychain.commit(original.as_ref(), None)
}

pub async fn auth_request_access(email: String, name: String, label: String) -> CmdResult<()> {
    Client::default()
        .request_access(&email, &name, &label)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Mem(Mutex<Option<Session>>);
    impl Store for Mem {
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
    fn session(expires_at: u64) -> Session {
        Session {
            email: "rook@example.test".into(),
            user_id: "u1".into(),
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_at,
        }
    }

    #[test]
    fn local_drafts_require_a_current_identified_session() {
        let store = Mem::default();
        assert!(local_user(&store, 100).is_err());
        store.save(&session(101)).unwrap();
        assert_eq!(local_user(&store, 100).unwrap(), "u1");
        assert!(local_user(&store, 101).is_err());
        assert!(local_user(&store, 102).is_err());
        store
            .save(&Session {
                user_id: String::new(),
                ..session(110)
            })
            .unwrap();
        assert!(local_user(&store, 100).is_err());
    }

    #[test]
    fn refusals_read_as_next_steps() {
        let s = reqwest::StatusCode::UNPROCESSABLE_ENTITY;
        assert!(
            refusal(
                s,
                r#"{"error_code":"otp_disabled","msg":"Signups not allowed for otp"}"#
            )
            .contains("Create account")
        );
        assert!(refusal(s, r#"{"error_code":"otp_expired"}"#).contains("expired"));
        assert!(refusal(s, "not json").contains("couldn't reach"));
    }

    #[test]
    fn a_session_is_read_from_supabase_answer() {
        let v = serde_json::json!({
            "access_token": "a", "refresh_token": "r", "expires_in": 3600, "expires_at": 2000000000u64,
            "user": { "id": "u1", "email": "rook@example.test" }
        });
        assert_eq!(session_from(&v), Some(session(2_000_000_000)));
        for id in [serde_json::Value::Null, serde_json::json!("   ")] {
            let mut bad = v.clone();
            bad["user"]["id"] = id;
            assert!(session_from(&bad).is_none());
        }
        assert_eq!(session_from(&serde_json::json!({ "user": {} })), None);
    }

    #[test]
    fn only_a_rejected_refresh_signs_out() {
        use reqwest::StatusCode as S;
        let used = r#"{"error_code":"refresh_token_already_used","msg":"Invalid Refresh Token"}"#;
        assert!(refresh_rejected(S::BAD_REQUEST, used));
        assert!(refresh_rejected(
            S::BAD_REQUEST,
            r#"{"error":"invalid_grant"}"#
        ));
        assert!(!refresh_rejected(
            S::BAD_REQUEST,
            r#"{"error_code":"validation_failed"}"#
        ));
        assert!(!refresh_rejected(S::BAD_REQUEST, "<html>proxy</html>"));
        assert!(!refresh_rejected(S::TOO_MANY_REQUESTS, used));
        assert!(!refresh_rejected(S::SERVICE_UNAVAILABLE, used));
    }

    #[test]
    fn addresses_are_checked_before_asking() {
        assert!(valid_email("rook@example.test"));
        assert!(!valid_email("rook"));
        assert!(!valid_email("rook @example.test"));
    }

    #[tokio::test]
    async fn no_session_is_signed_out_and_a_fresh_one_is_signed_in() {
        let client = Client::new("http://127.0.0.1:9"); // never reached
        let store = Mem::default();
        assert!(!current(&store, &client).await.signed_in);
        store.save(&session(now() + 3600)).unwrap();
        let st = current(&store, &client).await;
        assert!(st.signed_in && !st.offline);
    }

    #[tokio::test]
    async fn an_expired_session_locks_offline() {
        // Port 9 (discard) refuses connections, as when the computer is offline.
        let client = Client::new("http://127.0.0.1:9");
        let store = Mem::default();
        store.save(&session(now() - 10)).unwrap();
        let st = current(&store, &client).await;
        assert!(!st.signed_in && st.offline && st.email.is_none());
        assert_eq!(stored_user(&store).unwrap(), "u1");
        assert!(checked_user(&store).is_err());
        assert!(store.load().is_some(), "the session is kept");
    }

    #[tokio::test]
    async fn bad_codes_never_reach_the_server() {
        let client = Client::new("http://127.0.0.1:9");
        assert!(
            client
                .verify("rook@example.test", "12a4")
                .await
                .unwrap_err()
                .contains("6-digit")
        );
        assert!(
            client
                .send_code("nope")
                .await
                .unwrap_err()
                .contains("email")
        );
    }

    #[tokio::test]
    async fn job_cannot_borrow_replacement_session() {
        let store = Mem::default();
        let mut first = session(now() + 3600);
        store.save(&first).unwrap();
        WORKSPACE
            .scope(first.user_id.clone(), async {
                assert!(checked_user(&store).is_ok());
                first.user_id = "other".into();
                store.save(&first).unwrap();
                assert!(checked_user(&store).is_err());
            })
            .await;
    }

    #[tokio::test]
    async fn stale_refresh_and_signout_preserve_replacement() {
        let store = Mem::default();
        let original = session(now() + 3600);
        let mut other = original.clone();
        other.user_id = "other".into();
        store.save(&other).unwrap();
        assert!(store.commit(Some(&original), None).is_err());
        assert!(store.commit(Some(&original), Some(&original)).is_err());
        let client = Client::new("http://127.0.0.1:9");
        let state = WORKSPACE
            .scope(original.user_id.clone(), current(&store, &client))
            .await;
        assert!(!state.signed_in);
        assert_eq!(store.load(), Some(other.clone()));
        store.commit(Some(&other), None).unwrap();
        assert!(store.load().is_none());
    }
}
