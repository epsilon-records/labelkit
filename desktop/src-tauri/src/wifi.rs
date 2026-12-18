//! A single short-lived, owner-attended invitation. No discovery, proxy or cloud.
mod http;
use crate::{AppState, CmdResult, auth, err, with};
use http::Request;
use if_addrs::{IfAddr, Ifv4Addr};
use labelkit_core::contracts::sheets::{self, Sheet};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, TcpListener},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use tauri::Manager;

#[derive(Default)]
pub struct Invitations(Mutex<Option<Invitation>>);

struct Invitation {
    listener: Option<TcpListener>,
    pending: Option<sheets::Submission>,
    network: Ifv4Addr,
    id: String,
    token: String,
    owner: String,
    label: String,
    release: String,
    payee: String,
    sheet: Sheet,
    reviewed: bool,
    heartbeat: Instant,
    opened: SystemTime,
    started: Instant,
}

const TTL: Duration = Duration::from_secs(300);
fn alive(heartbeat: Instant, opened: SystemTime, started: Instant) -> bool {
    heartbeat.elapsed() < Duration::from_secs(15)
        && started.elapsed() < TTL
        && opened.elapsed().is_ok_and(|age| age < TTL)
}

fn networks() -> CmdResult<Vec<Ifv4Addr>> {
    Ok(if_addrs::get_if_addrs()
        .map_err(err)?
        .into_iter()
        .filter(|i| i.is_oper_up() && (i.name.starts_with("en") || i.name.starts_with("wl")))
        .filter_map(|i| match i.addr {
            IfAddr::V4(v) if v.ip.is_private() && (8..=30).contains(&v.prefixlen) => Some(v),
            _ => None,
        })
        .collect())
}

fn local(net: &Ifv4Addr, peer: Ipv4Addr) -> bool {
    let mask = u32::from(net.netmask);
    peer.is_private() && peer != net.ip && u32::from(peer) & mask == u32::from(net.ip) & mask
}

#[tauri::command]
pub async fn sheet_view(
    state: tauri::State<'_, AppState>,
    label: String,
    release: String,
) -> CmdResult<Value> {
    auth::with_local_user(|user| {
        let addresses: Vec<_> = networks()?.into_iter().map(|n| n.ip).collect();
        with(&state, |c| {
            let sheet = sheets::current(c, user, &label, &release)?;
            let history = sheets::history(c, user, &label, &release)?;
            let digest = sheet.digest()?;
            Ok(json!({"sheet":sheet,"digest":digest,"history":history,"addresses":addresses}))
        })
    })
    .await
}

#[tauri::command]
pub async fn sheet_open(
    app: tauri::AppHandle,
    label: String,
    release: String,
    payee: String,
    digest: String,
    address: Ipv4Addr,
) -> CmdResult<Value> {
    auth::with_local_user(|user| {
        let state = app.state::<AppState>();
        let invitations = app.state::<Invitations>();
        let mut slot = invitations.0.lock().map_err(err)?;
        let sheet = with(&state, |c| sheets::current(c, user, &label, &release))?;
        sheet.payee(&payee).map_err(err)?;
        if sheet.digest().map_err(err)? != digest {
            return Err("Shares changed. Reopen the sheet.".into());
        }
        let network = networks()?
            .into_iter()
            .find(|n| n.ip == address)
            .ok_or("Select a private Wi-Fi address.")?;
        let listener = TcpListener::bind((address, 0)).map_err(err)?;
        listener.set_nonblocking(true).map_err(err)?;
        let host = listener.local_addr().map_err(err)?.to_string();
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(err)?;
        let token = secret.map(|byte| format!("{byte:02x}")).concat();
        let svg = qrcode::QrCode::new(format!("http://{host}/#{token}"))
            .map_err(err)?
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(300, 300)
            .build();
        let id = uuid::Uuid::now_v7().to_string();
        let response = json!({"id":id,"svg":svg});
        *slot = Some(Invitation {
            listener: Some(listener),
            pending: None,
            network,
            id: id.clone(),
            token,
            owner: user.into(),
            label,
            release,
            payee,
            sheet,
            reviewed: false,
            heartbeat: Instant::now(),
            started: Instant::now(),
            opened: SystemTime::now(),
        });
        let handle = app.clone();
        if let Err(e) = std::thread::Builder::new().spawn(move || listen(handle, id, host)) {
            *slot = None;
            return Err(err(e));
        }
        Ok(response)
    })
    .await
}

impl Invitations {
    pub fn clear(&self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None
        }
    }
    fn active<T>(&self, id: &str, f: impl FnOnce(&mut Invitation) -> CmdResult<T>) -> CmdResult<T> {
        let mut slot = self.0.lock().map_err(err)?;
        let invite = slot
            .as_mut()
            .filter(|i| i.id == id)
            .ok_or("Invitation closed.")?;
        if !alive(invite.heartbeat, invite.opened, invite.started) {
            *slot = None;
            return Err("Invitation expired.".into());
        }
        f(invite)
    }
    fn close(&self, id: &str) {
        if let Ok(mut slot) = self.0.lock()
            && slot.as_ref().is_some_and(|i| i.id == id)
        {
            *slot = None
        }
    }
}

#[tauri::command]
pub fn sheet_close(state: tauri::State<'_, Invitations>, id: String) {
    state.close(&id)
}

impl Invitation {
    fn handle(
        &mut self,
        state: &tauri::State<'_, AppState>,
        user: &str,
        request: Request,
    ) -> CmdResult<String> {
        let token = match &request {
            Request::Review { token } | Request::Sign { token, .. } => token,
        };
        if self.token.is_empty() || token != &self.token {
            return Err("Invalid invitation.".into());
        }
        self.check(state, user)?;
        let expected = self.sheet.digest().map_err(err)?;
        match request {
            Request::Review { .. } => {
                let payee = self.sheet.payee(&self.payee).map_err(err)?;
                self.reviewed = true;
                Ok(json!({"sheet":self.sheet.terms(),"digest":expected,"payee":payee}).to_string())
            }
            Request::Sign {
                digest,
                name,
                consent,
                ..
            } if self.reviewed && digest == expected => {
                let mut nonce = [0; 32];
                getrandom::fill(&mut nonce).map_err(err)?;
                let pending =
                    sheets::Submission::new(&self.sheet, user, &self.payee, &name, consent, nonce)
                        .map_err(err)?;
                let response = json!({"code":pending.code()}).to_string();
                self.pending = Some(pending);
                self.token.clear();
                self.listener = None;
                Ok(response)
            }
            _ => Err("Review first.".into()),
        }
    }

    fn check(&self, state: &tauri::State<'_, AppState>, user: &str) -> CmdResult<()> {
        if self.owner != user || !networks()?.contains(&self.network) {
            return Err("Owner or network changed.".into());
        }
        let digest = with(state, |c| {
            sheets::current(c, user, &self.label, &self.release)?.digest()
        })?;
        if digest != self.sheet.digest().map_err(err)? {
            return Err("Shares changed.".into());
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn sheet_ping(app: tauri::AppHandle, id: String) -> CmdResult<Value> {
    let invitations = app.state::<Invitations>();
    let result = auth::with_local_user(|user| {
        invitations.active(&id, |i| {
            i.check(&app.state(), user)?;
            i.heartbeat = Instant::now();
            Ok(json!(i.pending))
        })
    })
    .await;
    if result.is_err() {
        invitations.close(&id)
    }
    result
}

/// The HTTP listener has no route to this command. A failed decision consumes the
/// invitation as well, so no attempt can be retried after rejection.
#[tauri::command]
pub async fn sheet_confirm(
    app: tauri::AppHandle,
    id: String,
    digest: String,
    code: String,
    verified: bool,
) -> CmdResult<()> {
    let invitations = app.state::<Invitations>();
    let result = auth::with_local_user(|user| {
        invitations.active(&id, |i| {
            let state = app.state::<AppState>();
            i.check(&state, user)?;
            if i.sheet.digest().map_err(err)? != digest {
                return Err("Review the submitted terms again.".into());
            }
            let pending = i.pending.take().ok_or("No pending signature.")?;
            with(&state, |c| {
                if !alive(i.heartbeat, i.opened, i.started) {
                    return Err(labelkit_core::Error::Invalid("Invitation expired.".into()));
                }
                pending.confirm(c, user, &i.sheet, &code, verified)
            })
        })
    })
    .await;
    invitations.close(&id);
    result
}

fn listen(app: tauri::AppHandle, id: String, host: String) {
    let invitations = app.state::<Invitations>();
    loop {
        let accepted = invitations.active(&id, |i| {
            let Some(listener) = &i.listener else {
                return Ok(None);
            };
            match listener.accept() {
                Ok((socket, peer)) => Ok(Some((
                    socket,
                    matches!(peer.ip(),std::net::IpAddr::V4(ip) if local(&i.network,ip)),
                ))),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(err(e)),
            }
        });
        match accepted {
            Ok(None) => std::thread::sleep(Duration::from_millis(75)),
            Ok(Some((socket, true))) => http::serve(socket, &host, |req| {
                tauri::async_runtime::block_on(auth::with_local_user(|user| {
                    invitations.active(&id, |i| i.handle(&app.state(), user, req))
                }))
                .ok()
            }),
            Ok(Some((_, false))) => continue,
            Err(_) => break,
        }
    }
    invitations.close(&id);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_the_right_invitation_drops_the_listener() {
        let invitations = Invitations::default();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let sheet = serde_json::from_value(json!({
            "label_id":"a","release_id":"b","revision":1,"label":"A","title":"B",
            "upc":"036000291452","shares":[],"remainder":1000000,"consent":"Review"
        }))
        .unwrap();
        *invitations.0.lock().unwrap() = Some(Invitation {
            listener: Some(listener),
            pending: None,
            network: Ifv4Addr {
                ip: Ipv4Addr::LOCALHOST,
                netmask: Ipv4Addr::new(255, 0, 0, 0),
                prefixlen: 8,
                broadcast: None,
            },
            id: "current".into(),
            token: "private".into(),
            owner: "owner".into(),
            label: "a".into(),
            release: "b".into(),
            payee: "payee".into(),
            sheet,
            reviewed: false,
            heartbeat: Instant::now(),
            started: Instant::now(),
            opened: SystemTime::now(),
        });
        invitations.close("previous");
        assert!(invitations.active("previous", |_| Ok(())).is_err());
        assert!(invitations.active("current", |_| Ok(())).is_ok());
        invitations.close("current");
        assert!(invitations.active("current", |_| Ok(())).is_err());
        TcpListener::bind(address).unwrap();
    }

    #[test]
    fn reject_routed_peers_and_expired_windows() {
        let network = Ifv4Addr {
            ip: Ipv4Addr::new(192, 168, 2, 1),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            prefixlen: 24,
            broadcast: None,
        };
        assert!(local(&network, Ipv4Addr::new(192, 168, 2, 2)));
        for peer in [
            network.ip,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(192, 168, 3, 2),
            Ipv4Addr::new(203, 0, 113, 1),
        ] {
            assert!(!local(&network, peer));
        }
        let now = Instant::now();
        let wall = SystemTime::now();
        assert!(alive(now, wall, now));
        assert!(!alive(now - Duration::from_secs(16), wall, now));
        assert!(!alive(now, wall - TTL, now));
        assert!(!alive(now, wall, now - TTL));
    }
}
