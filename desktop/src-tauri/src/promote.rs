//! Promote (knowledge labelkit 0070): the Mac app's side of posting to Instagram and TikTok.
//!
//! Everything here runs as the signed-in user against Supabase: reads through the API (row-level
//! security limits them to the user's labels), changes through the `promote_*` functions, media
//! into the private `promote-media` bucket under the label's folder. The app never sees a platform
//! token; connecting an account happens in the browser and ends in the `promote-connect` function.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

use crate::CmdResult;
use crate::auth::{PUBLISHABLE_KEY, SUPABASE_URL, session};

/// The largest file the bucket takes (512 MB), checked before uploading.
const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LabelRef {
    pub org_id: String,
    pub name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoteAccount {
    pub id: String,
    pub platform: String,
    pub handle: String,
    pub connected: bool,
    pub token_expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromotePost {
    pub id: String,
    pub updated_at: String,
    pub account_id: String,
    pub kind: String,
    pub caption: String,
    pub media_path: String,
    pub release_ref: Option<String>,
    pub scheduled_at: String,
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub permalink: Option<String>,
    pub published_at: Option<String>,
    /// Set while a platform has the post; on a failed post it means it may be live.
    pub pending_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromoteState {
    pub accounts: Vec<PromoteAccount>,
    pub posts: Vec<PromotePost>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PostDraft {
    pub id: Option<String>,
    pub org_id: String,
    pub account_id: String,
    pub kind: String,
    pub caption: String,
    pub media_path: String,
    /// RFC 3339 with an offset, as the date and time fields produce it.
    pub scheduled_at: String,
    pub release_ref: Option<String>,
}

/// Which kinds of post a file can be, from its extension: (content type, kinds).
pub fn media_type(path: &Path) -> Option<(&'static str, &'static [&'static str])> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        // Instagram takes JPEG only for images.
        "jpg" | "jpeg" => Some(("image/jpeg", &["image"])),
        "mp4" => Some(("video/mp4", &["reel", "video"])),
        "mov" => Some(("video/quicktime", &["reel", "video"])),
        _ => None,
    }
}

/// Where an upload goes: `<org id>/<new id>.<ext>`, the folder the bucket's policies check.
pub fn media_object(org_id: &str, path: &Path) -> Result<String, String> {
    if uuid::Uuid::parse_str(org_id).is_err() {
        return Err("That label isn't valid.".into());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|_| media_type(path).is_some())
        .ok_or("Promote takes JPEG images and MP4 or MOV videos.")?;
    Ok(format!("{org_id}/{}.{ext}", uuid::Uuid::now_v7()))
}

/// Only send the user's browser to the platforms' own sign-in pages.
pub fn sign_in_url_ok(url: &str) -> bool {
    url.starts_with("https://www.instagram.com/oauth/authorize?")
        || url.starts_with("https://www.tiktok.com/v2/auth/authorize/?")
}

/// What the database said, in words a person can act on.
pub fn refusal(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = v["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or("");
    match (status, v["code"].as_str()) {
        (_, Some("42501")) => "Your role in this label can't do that.".into(),
        (_, Some("22023")) | (_, Some("55000")) if !message.is_empty() => {
            let mut m = message.to_string();
            if let Some(first) = m.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            format!("{m}.")
        }
        (401, _) => "Sign in to LabelKit again.".into(),
        _ if !message.is_empty() => message.to_string(),
        _ => format!("LabelKit's server answered {status}."),
    }
}

struct Api {
    http: reqwest::Client,
    token: String,
}

impl Api {
    async fn new() -> Result<Self, String> {
        let s = session().await?;
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .map_err(crate::err)?,
            token: s.access_token,
        })
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{SUPABASE_URL}{path}"))
            .header("apikey", PUBLISHABLE_KEY)
            .bearer_auth(&self.token)
    }

    async fn send(&self, rb: reqwest::RequestBuilder) -> Result<Value, String> {
        let res = rb.send().await.map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                "You're offline, or LabelKit's server can't be reached.".to_string()
            } else {
                crate::err(e)
            }
        })?;
        let status = res.status().as_u16();
        let text = res.text().await.map_err(crate::err)?;
        if !(200..300).contains(&status) {
            return Err(refusal(status, &text));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.send(self.req(reqwest::Method::GET, path)).await
    }

    async fn rpc(&self, name: &str, args: Value) -> Result<Value, String> {
        self.send(
            self.req(reqwest::Method::POST, &format!("/rest/v1/rpc/{name}"))
                .json(&args),
        )
        .await
    }
}

fn check_id(id: &str) -> Result<(), String> {
    uuid::Uuid::parse_str(id)
        .map(|_| ())
        .map_err(|_| "That isn't a valid id.".to_string())
}

#[tauri::command]
pub async fn promote_labels() -> CmdResult<Vec<LabelRef>> {
    let api = Api::new().await?;
    let user = session().await?.user_id;
    check_id(&user)?;
    let rows = api
        .get(&format!(
            "/rest/v1/memberships?select=org_id,role,orgs(name)&user_id=eq.{user}&order=created_at"
        ))
        .await?;
    Ok(rows
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| LabelRef {
                    org_id: r["org_id"].as_str().unwrap_or("").to_string(),
                    name: r["orgs"]["name"].as_str().unwrap_or("").to_string(),
                    role: r["role"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default())
}

#[tauri::command]
pub async fn promote_state(org_id: String) -> CmdResult<PromoteState> {
    check_id(&org_id)?;
    let api = Api::new().await?;
    let accounts = api
        .get(&format!(
            "/rest/v1/promote_accounts?select=id,platform,handle,connected,token_expires_at&org_id=eq.{org_id}&order=platform"
        ))
        .await?;
    let posts = api
        .get(&format!(
            "/rest/v1/promote_posts?select=id,updated_at,account_id,kind,caption,media_path,release_ref,scheduled_at,status,attempts,last_error,permalink,published_at,pending_ref&org_id=eq.{org_id}&order=scheduled_at.desc&limit=200"
        ))
        .await?;
    Ok(PromoteState {
        accounts: serde_json::from_value(accounts).map_err(crate::err)?,
        posts: serde_json::from_value(posts).map_err(crate::err)?,
    })
}

/// Asks for the platform's sign-in page and opens it in the browser. The account shows up in
/// LabelKit once the browser comes back to the `promote-connect` function.
#[tauri::command]
pub async fn promote_connect(org_id: String, platform: String) -> CmdResult<()> {
    check_id(&org_id)?;
    if platform != "instagram" && platform != "tiktok" {
        return Err("Promote connects Instagram and TikTok.".into());
    }
    let api = Api::new().await?;
    let v = api
        .send(
            api.req(reqwest::Method::POST, "/functions/v1/promote-connect")
                .json(&json!({ "org": org_id, "platform": platform })),
        )
        .await?;
    let url = v["url"].as_str().unwrap_or("");
    if !sign_in_url_ok(url) {
        return Err("LabelKit's server sent back an unexpected sign-in page.".into());
    }
    open_in_browser(url)
}

#[cfg(target_os = "macos")]
fn open_in_browser(url: &str) -> CmdResult<()> {
    std::process::Command::new("open")
        .arg(url)
        .status()
        .map_err(crate::err)
        .and_then(|s| {
            if s.success() {
                Ok(())
            } else {
                Err("The browser didn't open.".into())
            }
        })
}

#[cfg(not(target_os = "macos"))]
fn open_in_browser(_url: &str) -> CmdResult<()> {
    Err("Connecting accounts works on the Mac app.".into())
}

/// Uploads a JPEG, MP4 or MOV into the label's folder and returns where it went.
#[tauri::command]
pub async fn promote_upload(org_id: String, path: String) -> CmdResult<String> {
    let path = Path::new(&path);
    let (content_type, _) =
        media_type(path).ok_or("Promote takes JPEG images and MP4 or MOV videos.")?;
    let size = std::fs::metadata(path).map_err(crate::err)?.len();
    if size == 0 {
        return Err("That file is empty.".into());
    }
    if size > MAX_MEDIA_BYTES {
        return Err("That file is over 512 MB.".into());
    }
    let bytes = tokio_read(path).await?;
    upload(&org_id, path, content_type, bytes).await
}

/// Read only an attached catalogue asset, never a path supplied by the webview.
#[tauri::command]
pub async fn campaign_asset(
    state: tauri::State<'_, crate::AppState>,
    release: String,
    asset: String,
) -> CmdResult<tauri::ipc::Response> {
    let detail = crate::with(&state, |cat| cat.release_detail(&release))?;
    let file = detail
        .assets
        .into_iter()
        .find(|a| a.id == asset)
        .ok_or("Missing release asset.")?;
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Read;
        if file.bytes <= 0 || file.bytes > 256 * 1024 * 1024 {
            return Err("Campaign files must be between 1 byte and 256 MB.".to_string());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(file.path)
            .map_err(crate::err)?
            .take(file.bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(crate::err)?;
        if bytes.len() != file.bytes as usize {
            return Err("File changed. Attach it again.".to_string());
        }
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
    .map_err(crate::err)?
}

#[tauri::command]
pub async fn campaign_upload(request: tauri::ipc::Request<'_>) -> CmdResult<String> {
    let org = request
        .headers()
        .get("x-org")
        .and_then(|v| v.to_str().ok())
        .ok_or("Missing label.")?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("Expected media.".into());
    };
    if bytes.is_empty() || bytes.len() as u64 > MAX_MEDIA_BYTES {
        return Err("Invalid media size.".into());
    }
    let path = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Path::new("still.jpg")
    } else if bytes.get(4..8) == Some(b"ftyp") {
        Path::new("clip.mp4")
    } else {
        return Err("Expected JPEG or MP4.".into());
    };
    upload(org, path, media_type(path).unwrap().0, bytes.clone()).await
}

async fn upload(
    org_id: &str,
    path: &Path,
    content_type: &str,
    bytes: Vec<u8>,
) -> CmdResult<String> {
    let object = media_object(org_id, path)?;
    let api = Api::new().await?;
    api.send(
        api.req(
            reqwest::Method::POST,
            &format!("/storage/v1/object/promote-media/{object}"),
        )
        .header("Content-Type", content_type)
        .body(bytes),
    )
    .await?;
    Ok(object)
}

async fn tokio_read(path: &Path) -> CmdResult<Vec<u8>> {
    let path = path.to_path_buf();
    tauri::async_runtime::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(crate::err)?
        .map_err(crate::err)
}

#[tauri::command]
pub async fn promote_save(draft: PostDraft) -> CmdResult<String> {
    check_id(&draft.org_id)?;
    check_id(&draft.account_id)?;
    if let Some(id) = &draft.id {
        check_id(id)?;
    }
    if draft.caption.chars().count() > 2200 {
        return Err("Captions can be up to 2,200 characters.".into());
    }
    time::OffsetDateTime::parse(
        &draft.scheduled_at,
        &time::format_description::well_known::Rfc3339,
    )
    .map_err(|_| "Pick a date and time for the post.".to_string())?;
    let api = Api::new().await?;
    let v = api
        .rpc(
            "promote_save_post",
            json!({
                "p_id": draft.id,
                "p_org": draft.org_id,
                "p_account": draft.account_id,
                "p_kind": draft.kind,
                "p_caption": draft.caption,
                "p_media_path": draft.media_path,
                "p_scheduled_at": draft.scheduled_at,
                "p_release_ref": draft.release_ref.filter(|r| !r.trim().is_empty()),
            }),
        )
        .await?;
    Ok(v.as_str().unwrap_or("").to_string())
}

#[tauri::command]
pub async fn promote_approve(id: String, updated_at: String) -> CmdResult<()> {
    check_id(&id)?;
    Api::new()
        .await?
        .rpc(
            "promote_approve_reviewed_post",
            json!({ "p_id": id, "p_updated_at": updated_at }),
        )
        .await
        .map(|_| ())
}

#[tauri::command]
pub async fn promote_cancel(id: String) -> CmdResult<()> {
    check_id(&id)?;
    Api::new()
        .await?
        .rpc("promote_cancel_post", json!({ "p_id": id }))
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORG: &str = "a0000000-0000-4000-8000-00000000000a";

    #[test]
    fn media_types() {
        assert_eq!(
            media_type(Path::new("/x/Cover.JPG")).unwrap().0,
            "image/jpeg"
        );
        assert_eq!(
            media_type(Path::new("a.mov")).unwrap(),
            ("video/quicktime", &["reel", "video"][..])
        );
        assert!(media_type(Path::new("a.png")).is_none());
        assert!(media_type(Path::new("noext")).is_none());
    }

    #[test]
    fn objects_go_in_the_labels_folder() {
        let o = media_object(ORG, Path::new("/Users/n/Teaser.MP4")).unwrap();
        assert!(o.starts_with(&format!("{ORG}/")));
        assert!(o.ends_with(".mp4"));
        assert!(media_object("../etc", Path::new("a.mp4")).is_err());
        assert!(media_object(ORG, Path::new("a.gif")).is_err());
    }

    #[test]
    fn only_platform_sign_in_pages_open() {
        assert!(sign_in_url_ok(
            "https://www.instagram.com/oauth/authorize?client_id=1"
        ));
        assert!(sign_in_url_ok(
            "https://www.tiktok.com/v2/auth/authorize/?client_key=1"
        ));
        assert!(!sign_in_url_ok("https://evil.example/oauth/authorize?"));
        assert!(!sign_in_url_ok(
            "https://www.instagram.com.evil.example/oauth/authorize?"
        ));
        assert!(!sign_in_url_ok("file:///etc/passwd"));
    }

    #[test]
    fn refusals_read_well() {
        assert_eq!(
            refusal(403, r#"{"code":"42501","message":"not allowed"}"#),
            "Your role in this label can't do that."
        );
        assert_eq!(
            refusal(
                400,
                r#"{"code":"55000","message":"a published post cannot be edited"}"#
            ),
            "A published post cannot be edited."
        );
        assert_eq!(refusal(401, "{}"), "Sign in to LabelKit again.");
        assert_eq!(refusal(502, ""), "LabelKit's server answered 502.");
    }
}
