//! One durable transition at a time. The queue lives beside the local catalogue,
//! outside its sync boundary. Neither tokens nor signed URLs enter a checkpoint.
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

const PART: usize = 8 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
fn local(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize, Deserialize)]
pub struct Source {
    pub release: String,
    pub owner: String,
    pub format: String,
    pub bytes: u64,
    pub digest: String,
    pub path: String,
    pub title: String,
    pub org: String,
    pub asset: String,
}
#[derive(Serialize, Deserialize)]
struct Job {
    id: String,
    source: Source,
    hashes: Vec<Vec<u8>>,
    tags: Vec<String>,
    phase: String,
}
#[derive(Serialize)]
pub struct Progress {
    pub id: String,
    pub title: String,
    pub org: String,
    pub release: String,
    pub name: String,
    pub status: String,
    pub done: usize,
    pub total: usize,
}

fn block(source: &Source, i: usize) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(&source.path)?;
    let offset = (i * PART) as u64;
    if file.metadata()?.len() != source.bytes || offset >= source.bytes {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0; PART.min((source.bytes - offset) as usize)];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

pub struct Queue(Connection);
impl Queue {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path).map_err(local)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS transfers(
 id TEXT PRIMARY KEY,user TEXT NOT NULL,org TEXT NOT NULL,release TEXT NOT NULL,asset TEXT NOT NULL,
 job TEXT NOT NULL,status TEXT NOT NULL,cancel INTEGER DEFAULT 0,revision INTEGER DEFAULT 0,
 UNIQUE(user,org,release,asset))",
        )
        .map_err(local)?;
        Ok(Self(db))
    }
    pub fn enqueue(&self, user: &str, source: Source) -> Result<()> {
        if source.bytes == 0
            || source.bytes > 1 << 32
            || (source.format != "WAV" && source.bytes > 50_000_000)
        {
            return Err("File size is outside the upload limits.".into());
        }
        let mut hashes = vec![];
        let mut whole = Sha256::new();
        for i in 0..(source.bytes as usize).div_ceil(PART) {
            let data = block(&source, i).map_err(local)?;
            whole.update(&data);
            hashes.push(Sha256::digest(&data).to_vec());
        }
        let digest: String = whole
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest != source.digest {
            return Err("File changed. Check it again before uploading.".into());
        }
        let job = Job {
            id: uuid::Uuid::now_v7().to_string(),
            source,
            hashes,
            tags: vec![],
            phase: "start".into(),
        };
        self.0.execute("INSERT INTO transfers(id,user,org,release,asset,job,status) VALUES(?,?,?,?,?,?,'queued')
 ON CONFLICT(user,org,release,asset) DO UPDATE SET id=excluded.id,job=excluded.job,status='queued',cancel=0,revision=0
 WHERE transfers.status IN ('cancelled','expired','rejected','denied','invalid')",
 params![job.id,user,job.source.org,job.source.release,job.source.asset,serde_json::to_string(&job).map_err(local)?]).map_err(local)?;
        Ok(())
    }
    pub fn list(&self, user: &str) -> Result<Vec<Progress>> {
        let mut stmt = self
            .0
            .prepare("SELECT job,status,cancel FROM transfers WHERE user=? ORDER BY rowid DESC")
            .map_err(local)?;
        let rows = stmt
            .query_map([user], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .map_err(local)?;
        rows.map(|row| {
            let (data, status, cancel) = row.map_err(local)?;
            let j: Job = serde_json::from_str(&data).map_err(local)?;
            Ok(Progress {
                id: j.id,
                title: j.source.title,
                org: j.source.org,
                release: j.source.release,
                name: Path::new(&j.source.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                status: if cancel { "cancelling".into() } else { status },
                done: j.tags.len(),
                total: j.hashes.len(),
            })
        })
        .collect()
    }
    pub fn cancel(&self, user: &str, id: &str) -> Result<()> {
        self.0.execute("UPDATE transfers SET cancel=1, revision=revision+1 WHERE user=? AND id=? AND status NOT IN ('ready','rejected','expired','cancelled')",params![user,id]).map_err(local)?;
        Ok(())
    }
}

pub struct Client {
    http: reqwest::Client,
    endpoint: String,
    key: String,
}
impl Client {
    pub fn new(base: &str, key: &str) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(180))
                .build()
                .map_err(local)?,
            endpoint: format!("{base}/functions/v1/desktop-upload"),
            key: key.into(),
        })
    }
    async fn advance(&self, j: &mut Job, token: &str, cancel: bool) -> Option<String> {
        let s = &j.source;
        let i = j.tags.len();
        let action = if cancel { "cancel" } else { &j.phase };
        let mut body = json!({
            "id":j.id, "release":s.release, "owner":s.owner, "org":s.org,
            "format":s.format, "bytes":s.bytes, "digest":s.digest, "action":action
        });
        let mut bytes = None;
        if action == "part" {
            let Ok(data) = block(s, i) else {
                return Some("changed".into());
            };
            if Sha256::digest(&data).as_slice() != j.hashes[i] {
                return Some("changed".into());
            }
            bytes = Some(data);
            body["part"] = json!(i + 1);
        }
        if action == "finish" {
            // The file may have been edited in an already acknowledged part while
            // the app was closed. Never publish that stale revision as current.
            for (index, expected) in j.hashes.iter().enumerate() {
                let Ok(data) = block(s, index) else {
                    return Some("changed".into());
                };
                if Sha256::digest(data).as_slice() != expected.as_slice() {
                    return Some("changed".into());
                }
            }
            body["tags"] = json!(j.tags);
        }
        let res = self
            .http
            .post(&self.endpoint)
            .header("apikey", &self.key)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json::<Value>()
            .await
            .ok()?;
        match res["status"].as_str()? {
            "pending" if action == "start" => {
                j.phase = "part".into();
                Some("uploading".into())
            }
            "pending" if action == "part" => {
                let url = reqwest::Url::parse(res["url"].as_str()?).ok()?;
                if !(url.scheme() == "https"
                    && url.host_str()?.ends_with(".r2.cloudflarestorage.com")
                    || cfg!(test) && url.host_str() == Some("127.0.0.1"))
                {
                    return None;
                }
                let response = self.http.put(url).body(bytes?).send().await.ok()?;
                if !response.status().is_success() {
                    return None;
                }
                let tag = response.headers().get("etag")?.to_str().ok()?;
                let hex = tag.trim_matches('"');
                if hex.is_empty()
                    || hex.len() > 128
                    || !hex.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                {
                    return None;
                }
                j.tags.push(tag.into());
                if j.tags.len() == j.hashes.len() {
                    j.phase = "finish".into();
                }
                Some("uploading".into())
            }
            "verifying" => {
                j.phase = "verify".into();
                Some("verifying".into())
            }
            status @ ("cancelled" | "expired" | "denied" | "ready" | "invalid" | "rejected"
            | "full") => Some(status.into()),
            _ => None,
        }
    }
    pub async fn step(&self, path: &Path, user: &str, token: &str, id: &str) -> Result<()> {
        let (data, cancel, revision): (String, bool, i64) = Queue::open(path)?
            .0
            .query_row(
                "SELECT job,cancel,revision FROM transfers WHERE user=? AND id=?",
                params![user, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(local)?;
        let mut job: Job = serde_json::from_str(&data).map_err(local)?;
        let status = self
            .advance(&mut job, token, cancel)
            .await
            .unwrap_or_else(|| "retrying".into());
        // A cancellation requested during a PUT must survive the old response.
        Queue::open(path)?.0.execute("UPDATE transfers SET job=?,status=?,revision=revision+1,cancel=? WHERE user=? AND id=? AND revision=?",
 params![serde_json::to_string(&job).map_err(local)?,status,cancel && status=="retrying",user,id,revision]).map_err(local)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn source(dir: &Path, data: &[u8]) -> Source {
        let path = dir.join("master.wav");
        std::fs::write(&path, data).unwrap();
        Source {
            release: "local".into(),
            owner: "track".into(),
            format: "WAV".into(),
            bytes: data.len() as u64,
            digest: Sha256::digest(data)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            path: path.to_str().unwrap().into(),
            title: "Test".into(),
            org: "label".into(),
            asset: "asset".into(),
        }
    }

    #[test]
    fn a_shared_recording_has_one_transfer_per_release_and_destination() {
        let dir = tempfile::tempdir().unwrap();
        let db = Queue::open(&dir.path().join("queue")).unwrap();
        for (org, release) in [("a", "one"), ("a", "one"), ("a", "two"), ("b", "two")] {
            let mut item = source(dir.path(), b"RIFF0000WAVE");
            item.org = org.into();
            item.release = release.into();
            db.enqueue("user", item).unwrap();
        }
        assert_eq!(db.list("user").unwrap().len(), 3);
    }

    #[tokio::test]
    async fn changed_file_is_never_sent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue");
        let q = Queue::open(&path).unwrap();
        let s = source(dir.path(), b"RIFF0000WAVE");
        let file = s.path.clone();
        q.enqueue("one", s).unwrap();
        assert!(q.list("two").unwrap().is_empty());
        let id = q.list("one").unwrap()[0].id.clone();
        q.0.execute(
            "UPDATE transfers SET job=json_set(job,'$.phase','part')",
            [],
        )
        .unwrap();
        std::fs::write(file, b"RIFF1111WAVE").unwrap();
        Client::new("http://127.0.0.1:1", "key")
            .unwrap()
            .step(&path, "one", "secret", &id)
            .await
            .unwrap();
        assert_eq!(q.list("one").unwrap()[0].status, "changed");
        q.cancel("one", &id).unwrap();
        assert_eq!(
            Queue::open(&path).unwrap().list("one").unwrap()[0].status,
            "cancelling"
        );
    }

    #[tokio::test]
    async fn restart_and_resign_after_expiry_and_network_loss() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let url = base.clone();
        let server = std::thread::spawn(move || {
            for n in 0..12 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut input = BufReader::new(&socket);
                let mut line = String::new();
                input.read_line(&mut line).unwrap();
                let mut length = 0;
                let mut auth = false;
                loop {
                    let mut header = String::new();
                    input.read_line(&mut header).unwrap();
                    if header == "\r\n" {
                        break;
                    }
                    if let Some(size) = header.to_lowercase().strip_prefix("content-length: ") {
                        length = size.trim().parse().unwrap();
                    }
                    auth |= header.to_lowercase().starts_with("authorization:");
                }
                let mut body = vec![0; length];
                input.read_exact(&mut body).unwrap();
                let mut status = "200 OK";
                let mut tag = "";
                let response = if line.starts_with("PUT") {
                    assert!(!auth);
                    match n {
                        2 => {
                            assert_eq!(length, PART);
                            tag = "etag: aa\r\n";
                        }
                        4 => status = "403 Forbidden",
                        6 => continue,
                        8 => {
                            assert!(line.contains("signature7"));
                            assert_eq!(body, b"end");
                            tag = "etag: bb\r\n";
                        }
                        _ => panic!("unexpected PUT"),
                    }
                    String::new()
                } else {
                    assert!(auth);
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    match n {
                        0 => json!({"status":"pending"}),
                        1 | 3 | 5 | 7 => {
                            assert_eq!(req["part"], if n == 1 { 1 } else { 2 });
                            json!({"status":"pending","url":format!("{url}/signature{n}")})
                        }
                        9 => {
                            assert_eq!(req["tags"], json!(["aa", "bb"]));
                            json!({"status":"verifying"})
                        }
                        10 => {
                            assert_eq!(req["action"], "verify");
                            json!({"status":"ready"})
                        }
                        11 => {
                            assert_eq!(req["action"], "cancel");
                            json!({"status":"cancelled"})
                        }
                        _ => panic!("unexpected call"),
                    }
                    .to_string()
                };
                write!(socket,"HTTP/1.1 {status}\r\nConnection: close\r\n{tag}Content-Length: {}\r\n\r\n{response}",response.len()).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue");
        let mut data = vec![0; PART];
        data[..12].copy_from_slice(b"RIFF0000WAVE");
        data.extend_from_slice(b"end");
        let q = Queue::open(&path).unwrap();
        q.enqueue("one", source(dir.path(), &data)).unwrap();
        let id = q.list("one").unwrap()[0].id.clone();
        drop(q);
        for expected in [
            "uploading",
            "uploading",
            "retrying",
            "retrying",
            "uploading",
            "verifying",
            "ready",
        ] {
            Client::new(&base, "key")
                .unwrap()
                .step(&path, "one", "secret", &id)
                .await
                .unwrap();
            let q = Queue::open(&path).unwrap();
            assert_eq!(q.list("one").unwrap()[0].status, expected);
            let saved: String =
                q.0.query_row("SELECT job FROM transfers", [], |row| row.get(0))
                    .unwrap();
            assert!(!saved.contains("signature") && !saved.contains("secret"));
        }
        let q = Queue::open(&path).unwrap();
        q.enqueue("two", source(dir.path(), b"RIFF0000WAVE"))
            .unwrap();
        let id = q.list("two").unwrap()[0].id.clone();
        q.cancel("two", &id).unwrap();
        Client::new(&base, "key")
            .unwrap()
            .step(&path, "two", "secret", &id)
            .await
            .unwrap();
        assert_eq!(q.list("two").unwrap()[0].status, "cancelled");
        server.join().unwrap();
    }
}
