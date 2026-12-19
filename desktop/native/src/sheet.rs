//! Owner-attended split sheets. Only one request can be in flight, including heartbeats.
use super::*;
use Request::*;
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(super) enum Request {
    #[default]
    View,
    Open {
        payee: String,
        name: String,
        digest: String,
        address: Ipv4Addr,
    },
    Ping(String),
    Close(String),
    Confirm {
        invite: String,
        digest: String,
        code: String,
    },
}

#[derive(Default)]
pub(super) struct Panel {
    pub request: Request,
    pub invite: String,
    address: Option<Ipv4Addr>,
    name: String,
    qr: Option<String>,
    pending: Value,
    due: Option<Instant>,
    notice: String,
}

fn pixels(matrix: &str) -> Option<String> {
    let n = matrix.lines().count();
    if !(29..=185).contains(&n) || matrix.lines().any(|l| l.len() != n) {
        return None;
    }
    let scale = 320usize.div_ceil(n);
    let side = (scale * n) as u32;
    let mut rgba = Vec::new();
    for row in matrix.lines() {
        for _ in 0..scale {
            for bit in row.bytes() {
                let v = match bit {
                    b'1' => 0,
                    b'0' => 255,
                    _ => return None,
                };
                for _ in 0..scale {
                    rgba.extend([v, v, v, 255]);
                }
            }
        }
    }
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut bytes,
        &rgba,
        side,
        side,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()))
}

impl Screen {
    fn send_sheet(&mut self, request: Request) {
        if self.busy || self.action != Action::Sheet {
            return;
        }
        self.sheet.due = matches!(request, Open { .. } | Ping(_))
            .then(|| Instant::now() + Duration::from_secs(3));
        self.sheet.request = request;
        self.submit(Action::Sheet);
    }

    pub(super) fn ping_if_due(&mut self) -> bool {
        if self.busy || !self.sheet.due.is_some_and(|t| t <= Instant::now()) {
            return false;
        }
        self.send_sheet(Ping(self.sheet.invite.clone()));
        true
    }

    fn decide(&mut self, accept: bool) {
        if self.busy || self.sheet.invite.is_empty() {
            return;
        }
        let invite = self.sheet.invite.clone();
        let pending = &self.sheet.pending;
        if accept {
            if !self.consent
                || pending.is_null()
                || pending["digest"] != self.result["digest"]
                || pending["name"] != self.sheet.name
                || string(pending, "code").is_empty()
            {
                return;
            }
            self.send_sheet(Confirm {
                invite,
                digest: string(pending, "digest"),
                code: string(pending, "code"),
            });
        } else {
            self.send_sheet(Close(invite));
        }
        self.consent = false;
        self.sheet.qr = None;
        self.sheet.pending = Value::Null;
    }

    pub(super) fn sheet_reply(&mut self, reply: CmdResult<Value>) {
        let request = std::mem::take(&mut self.sheet.request);
        let value = match reply {
            Ok(v) => v,
            Err(error) => {
                self.sheet = Panel::default();
                self.consent = false;
                self.result = Value::Null;
                if matches!(request, Ping(_) | Confirm { .. }) {
                    // Both commands consume a failed invitation. Re-read persisted receipts.
                    self.sheet.notice = format!("{error} Check signature history.");
                    self.send_sheet(View);
                } else {
                    self.message = error;
                }
                return;
            }
        };
        match request {
            View => {
                self.sheet.address = value["addresses"][0].as_str().and_then(|v| v.parse().ok());
                self.result = value;
            }
            Open { name, .. } => {
                self.sheet.invite = string(&value, "id");
                self.sheet.name = name;
                self.sheet.qr = value["matrix"].as_str().and_then(pixels);
                self.sheet.notice.clear();
                if self.sheet.qr.is_none() {
                    self.sheet.notice = "Cannot display invitation.".into();
                    self.decide(false);
                }
            }
            Ping(_) => {
                if value.is_null() && self.sheet.pending.is_null() {
                    return;
                }
                if value["digest"] != self.result["digest"]
                    || value["name"] != self.sheet.name
                    || string(&value, "code").is_empty()
                    || (!self.sheet.pending.is_null() && value != self.sheet.pending)
                {
                    self.sheet.notice = "Submission did not match the reviewed sheet.".into();
                    self.decide(false);
                    return;
                }
                self.sheet.qr = None;
                self.sheet.pending = value;
            }
            Close(_) | Confirm { .. } => {
                let notice = if matches!(request, Confirm { .. }) {
                    "Signature confirmed and saved.".into()
                } else {
                    format!(
                        "{} Invitation closed. No signature saved.",
                        self.sheet.notice
                    )
                };
                self.sheet = Panel {
                    notice,
                    ..Default::default()
                };
                self.result = Value::Null;
                self.send_sheet(View);
            }
        }
    }
}

fn timestamp(raw: &str) -> String {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let Ok(t) = OffsetDateTime::parse(raw, &Rfc3339) else {
        return raw.into();
    };
    let t = t.to_offset(time::UtcOffset::UTC);
    format!(
        "{:02}-{:02}-{} {:02}:{:02}:{:02} UTC",
        t.day(),
        t.month() as u8,
        t.year(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn percent(value: &Value) -> String {
    let n = value.as_u64().unwrap_or_default();
    format!("{}.{:04}%", n / 10000, n % 10000)
}

fn terms(mut pane: Form, record: &Value) -> Form {
    let sheet = &record["sheet"];
    pane = pane.child(body(format!(
        "{} · {} · UPC {}",
        string(sheet, "title"),
        string(sheet, "label"),
        string(sheet, "upc")
    )));
    for share in sheet["shares"].as_array().into_iter().flatten() {
        pane = pane.child(body(format!(
            "{} · {}",
            string(share, "payee"),
            percent(&share["share_ppm"])
        )));
    }
    pane.child(body(format!(
        "Label remainder · {} · Total 100%",
        percent(&sheet["remainder"])
    )))
    .child(body(string(sheet, "consent")))
    .child(body(format!("SHA-256 · {}", string(record, "digest"))))
}

pub(super) fn panel(s: &Screen, mut pane: Form) -> Form {
    let p = &s.sheet;
    let v = &s.result;
    if !p.notice.is_empty() {
        pane = pane.child(body(&p.notice));
    }
    pane=terms(pane,v).child(body("Use trusted Wi-Fi only. HTTP is unencrypted. Anyone with the QR code can read all shares and submit a name. Verify identity, terms and code in person within five minutes."));
    if !p.invite.is_empty() {
        if let Some(qr) = &p.qr {
            pane = pane
                .child(body(format!(
                    "{} · Scan on the same Wi-Fi. Closing discards the submission.",
                    p.name
                )))
                .child(item("qr", qr));
        }
        if !p.pending.is_null() {
            pane = pane
                .child(body(format!(
                    "Pending · {} · Compare phone code {}",
                    p.name,
                    string(&p.pending, "code")
                )))
                .child(button(
                    "verify-sheet",
                    "I verified this signer in person and matched the phone code and exact terms",
                    s.consent,
                    |s, _| {
                        if !s.busy && !s.sheet.pending.is_null() {
                            s.consent = !s.consent;
                        }
                    },
                ));
            if s.consent {
                pane = pane.child(button(
                    "confirm-sheet",
                    "Confirm and save signature",
                    true,
                    |s, _| s.decide(true),
                ));
            }
        }
        return pane.child(button(
            "close-sheet",
            "Close and discard invitation",
            false,
            |s, _| s.decide(false),
        ));
    }
    let history = v["history"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let shares = v["sheet"]["shares"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if shares.is_empty() {
        pane = pane.child(body("Set manual shares and reopen the sheet."));
    } else if p.address.is_none() {
        pane = pane.child(body(
            "Join a private IPv4 Wi-Fi network and reopen the sheet.",
        ));
    } else {
        for address in v["addresses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str()?.parse::<Ipv4Addr>().ok())
        {
            pane = pane.child(button(
                address.to_string(),
                format!("Wi-Fi · {address}"),
                p.address == Some(address),
                move |s, _| s.sheet.address = Some(address),
            ));
        }
        for share in shares {
            let payee = string(share, "payee_id");
            let name = string(share, "payee");
            if history
                .iter()
                .any(|h| h["digest"] == v["digest"] && h["payee_id"] == payee)
            {
                pane = pane.child(body(format!("{name} signed")));
            } else {
                pane = pane.child(button(
                    format!("invite-{payee}"),
                    format!("Open Wi-Fi invitation for {name}"),
                    false,
                    move |s, _| {
                        if let Some(address) = s.sheet.address
                            && s.sheet.invite.is_empty()
                        {
                            s.send_sheet(Open {
                                payee: payee.clone(),
                                name: name.clone(),
                                digest: string(&s.result, "digest"),
                                address,
                            });
                        }
                    },
                ));
            }
        }
    }
    pane = pane.child(body("Signature history"));
    if history.is_empty() {
        pane = pane.child(body("No signatures recorded."));
    }
    for h in history {
        pane = pane.child(body(format!(
            "{} · {} · Owner {}",
            string(h, "name"),
            timestamp(&string(h, "signed_at")),
            string(h, "owner")
        )));
        pane = terms(pane, h).child(body(if h["submitted_at"].is_null() {
            "Earlier receipt without owner confirmation".into()
        } else {
            format!(
                "Submitted {} · Owner confirmed code {}",
                timestamp(&string(h, "submitted_at")),
                string(h, "confirmation_code")
            )
        }));
    }
    pane
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sheet() -> (Screen, Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut s = Screen::new();
        s.smoke = false;
        s.signed_in = true;
        s.sender = Some(sender);
        s.select(Action::Sheet);
        s.receive(Ok(json!({"addresses":["192.168.1.2"],"digest":"reviewed",
            "sheet":{"shares":[{"payee_id":"p","payee":"Signer","share_ppm":123456}],"remainder":876544},
            "history":[]})));
        (s, jobs)
    }

    fn opened() -> Value {
        let qr = qrcode::QrCode::new("http://127.0.0.1/#disposable").unwrap();
        let matrix = qr.render::<char>().dark_color('1').light_color('0').build();
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(pixels(&matrix).unwrap())
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let side = image.width();
        let data = image.into_raw();
        let scale = side as usize / (qr.width() + 8);
        for y in 0..qr.width() {
            for x in 0..qr.width() {
                let offset = ((y + 4) * side as usize + (x + 4)) * scale * 4;
                assert_eq!(data[offset] == 0, qr[(x, y)] == qrcode::Color::Dark);
            }
        }
        json!({"id":"one","matrix":matrix})
    }

    fn pending() -> Value {
        json!({"name":"Signer","digest":"reviewed","code":"AA0011FF"})
    }

    fn poll(s: &mut Screen, jobs: &Receiver<Job>, reply: CmdResult<Value>) {
        s.sheet.due = Some(Instant::now());
        assert!(s.ping_if_due());
        assert!(!s.ping_if_due());
        assert!(matches!(jobs.try_recv().unwrap().sheet,Ping(id) if id=="one"));
        s.receive(reply);
    }

    #[test]
    fn owner_must_match_phone_before_saving_then_history_reloads() {
        let (s, jobs) = sheet();
        let mut app = Harness(s);
        app.click("invite-p");
        assert!(
            matches!(jobs.try_recv().unwrap().sheet,Open{payee,digest,address,..} if payee=="p" && digest=="reviewed" && address.octets()==[192,168,1,2])
        );
        app.update(|s, _| {
            s.receive(Ok(opened()));
            assert!(s.sheet.qr.is_some());
            s.select(Action::Logout);
            assert_eq!(s.action, Action::Sheet);
            poll(s, &jobs, Ok(Value::Null));
            poll(s, &jobs, Ok(pending()));
            assert!(s.sheet.qr.is_none());
            s.decide(true);
            assert!(jobs.try_recv().is_err());
        });
        assert!(app.find("confirm-sheet").is_none());
        app.click("verify-sheet");
        app.update(|s, _| poll(s, &jobs, Ok(pending())));
        app.click("confirm-sheet");
        let job = jobs.try_recv().unwrap();
        assert!(job.consent);
        assert!(
            matches!(job.sheet,Confirm{invite,digest,code} if invite=="one" && digest=="reviewed" && code=="AA0011FF")
        );
        app.update(|s, _| {
            s.decide(true);
            s.receive(Ok(Value::Null));
            assert!(s.sheet.invite.is_empty() && !s.consent);
            assert!(matches!(jobs.try_recv().unwrap().sheet, View));
            assert!(jobs.try_recv().is_err());
        });
    }

    #[test]
    fn release_splits_open_review_and_hide_already_signed_shares() {
        let (mut s, jobs) = sheet();
        s.label = "label-id".into();
        s.release = "release-id".into();
        let mut reviewed = s.result.take();
        reviewed["history"] = json!([{"payee_id":"p","digest":"reviewed"}]);
        s.select(Action::Splits);
        s.receive(Ok(json!([])));
        let mut app = Harness(s);
        app.click("review-split-sheet");
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.action, Action::Sheet);
        assert!(matches!(job.sheet, View));
        assert_eq!(job.release, "release-id");
        assert_eq!(job.label, "label-id");
        app.update(|s, _| s.receive(Ok(reviewed)));
        assert!(app.find("invite-p").is_none());
        assert_eq!(timestamp("2026-03-05T13:02:09Z"), "05-03-2026 13:02:09 UTC");
    }

    #[test]
    fn mismatch_rejection_and_expiry_discard_submission_and_consent() {
        for changed in ["name", "digest", "code", "reject", "expired"] {
            let (mut s, jobs) = sheet();
            s.send_sheet(Open {
                payee: "p".into(),
                name: "Signer".into(),
                digest: "reviewed".into(),
                address: s.sheet.address.unwrap(),
            });
            jobs.try_recv().unwrap();
            s.receive(Ok(opened()));
            poll(&mut s, &jobs, Ok(pending()));
            s.consent = true;
            match changed {
                "expired" => poll(&mut s, &jobs, Err("Invitation expired.".into())),
                "reject" => s.decide(false),
                key => {
                    let mut value = pending();
                    value[key] = json!("changed");
                    poll(&mut s, &jobs, Ok(value));
                }
            }
            if changed != "expired" {
                assert!(matches!(jobs.try_recv().unwrap().sheet,Close(id) if id=="one"));
                s.receive(Ok(Value::Null));
            }
            assert!(matches!(jobs.try_recv().unwrap().sheet, View));
            assert!(s.sheet.invite.is_empty() && !s.consent && s.sheet.pending.is_null());
            s.decide(true);
            assert!(jobs.try_recv().is_err());
        }
    }
}
