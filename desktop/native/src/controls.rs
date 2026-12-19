//! A single main-thread session. Hosts submit edits and an index from the last
//! form. Only Rust holds callbacks, review tokens, database handles and credentials.
use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};

#[derive(Default)]
pub(super) struct Field {
    pub text: String,
    pub focused: bool,
}
impl Field {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            focused: false,
        }
    }
    pub fn replace_text(&mut self, v: String) {
        self.text = v;
    }
    #[cfg(test)]
    pub fn insert(&mut self, t: &str) {
        self.text.push_str(t)
    }
}
#[derive(Default, Serialize)]
pub(super) struct Effect {
    pub import: bool,
    focus: String,
}
impl Effect {
    pub fn focus(&mut self, id: impl Into<String>, _: bool) {
        self.focus = id.into();
    }
}
#[derive(PartialEq)]
pub(super) enum Key {
    Command(char),
    Text(String),
    Enter,
    Escape,
    Down,
    Up,
    Delete,
    Backspace,
}
#[derive(Default, Copy, Clone)]
pub(super) struct Mods {
    pub alt: bool,
    pub cmd: bool,
}
pub(super) struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
}
impl KeyEvent {
    pub fn is_command(&self, c: char) -> bool {
        self.mods.cmd && self.key == Key::Command(c)
    }
}

type Callback = Box<dyn Fn(&mut Screen, &mut Effect)>;
#[derive(Default, Serialize)]
pub(super) struct Control {
    pub kind: &'static str,
    pub key: String,
    pub label: String,
    pub active: bool,
    pub index: usize,
    pub value: String,
    #[serde(skip)]
    pub press: Option<Callback>,
}
#[derive(Default, Serialize)]
pub(super) struct Form(pub Vec<Control>);
impl Form {
    pub fn child(mut self, mut other: Form) -> Self {
        self.0.append(&mut other.0);
        self
    }
}
pub(super) fn item(kind: &'static str, label: impl Into<String>) -> Form {
    Form(vec![Control {
        kind,
        label: label.into(),
        ..Default::default()
    }])
}
pub(super) fn body(label: impl Into<String>) -> Form {
    item("text", label)
}
pub(super) fn button(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    press: impl Fn(&mut Screen, &mut Effect) + 'static,
) -> Form {
    let key = key.into();
    let kind = if matches!(key.as_str(), "terms-consent" | "consent" | "verify-sheet") {
        "check"
    } else {
        "button"
    };
    Form(vec![Control {
        kind,
        key,
        label: label.into(),
        active,
        press: Some(Box::new(press)),
        ..Default::default()
    }])
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Event {
    revision: u64,
    press: Option<usize>,
    fields: std::collections::BTreeMap<usize, String>,
    files: Vec<PathBuf>,
    key: String,
    cmd: bool,
    alt: bool,
    typing: bool,
}

struct Session {
    screen: Screen,
    revision: u64,
    form: Form,
    buffer: CString,
}
impl Session {
    fn new() -> Self {
        let mut screen = Screen::new();
        start(&mut screen, true);
        Self {
            screen,
            revision: 0,
            form: Form::default(),
            buffer: CString::default(),
        }
    }
    fn handle(&mut self, input: &[u8]) -> Option<&CStr> {
        let s = &mut self.screen;
        let mut effect = Effect::default();
        if s.revoked.load(std::sync::atomic::Ordering::Acquire) {
            // Detach both channels before accepting another event. Even a late
            // reply from an old worker can no longer reach the new form.
            lock_session(s, &auth::Keychain);
        } else if input.is_empty() {
            if !poll(s) && self.revision != 0 {
                return None;
            }
        } else {
            let e: Event = serde_json::from_slice(input).ok()?;
            if self.revision != e.revision || s.busy {
                return None;
            }
            for f in &mut s.fields {
                f.focused = e.typing;
            }
            for (i, text) in e.fields {
                if self
                    .form
                    .0
                    .iter()
                    .any(|c| c.index == i && matches!(c.kind, "field" | "secure" | "multi"))
                {
                    s.fields.get_mut(i)?.text = text;
                }
            }
            if let Some(i) = e.press {
                let c = self.form.0.get(i)?;
                match c.kind {
                    "import" => s.import_paths(&e.files),
                    "open" | "save" => {
                        s.fields.get_mut(c.index)?.text = e.files.first()?.to_str()?.into()
                    }
                    _ => c.press.as_ref()?(s, &mut effect),
                }
            } else if !e.files.is_empty() {
                s.drop_files(&e.files)
            } else {
                let key = match e.key.as_str() {
                    "enter"
                        if e.typing
                            && matches!(
                                s.action,
                                Action::Search | Action::Edit | Action::Recording
                            ) =>
                    {
                        s.submit(s.action);
                        Key::Enter
                    }
                    "enter" => Key::Enter,
                    "escape" => Key::Escape,
                    "up" => Key::Up,
                    "down" => Key::Down,
                    "backspace" => Key::Backspace,
                    "delete" => Key::Delete,
                    _ if e.cmd => Key::Command(e.key.chars().next()?),
                    _ => Key::Text(e.key),
                };
                let event = KeyEvent {
                    key,
                    mods: Mods {
                        cmd: e.cmd,
                        alt: e.alt,
                    },
                };
                if !s.busy && !interactions::key(s, &event, &mut effect) {
                    return None;
                }
            }
        }
        let (sidebar, form) = view(s);
        self.form = form;
        self.revision += 1;
        #[cfg(feature = "rehearsal")]
        let test_press = rehearsal::next(s);
        #[cfg(not(feature = "rehearsal"))]
        let test_press: Option<&str> = None;
        let state = json!({"formId":s.form_id.to_string(),"failed":s.failed,"testPress":test_press,"revision":self.revision,"controls":self.form,"sidebar":sidebar,"action":format!("{:?}",s.action),
       "account":s.account,"effect":effect,"busy":s.busy,"message":s.message,"production":PRODUCTION});
        self.buffer = CString::new(state.to_string()).ok()?;
        Some(&self.buffer)
    }
}

thread_local! {static SESSION:RefCell<Session>=RefCell::new(Session::new());}
/// # Safety
/// Call only on the host UI thread with a valid NUL-terminated UTF-8 string.
/// Copy the response before the next call. Null means no form change.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn labelkit_event(input: *const c_char) -> *const c_char {
    if input.is_null() {
        return std::ptr::null();
    }
    let bytes = unsafe { CStr::from_ptr(input) }.to_bytes();
    SESSION.with(|session| {
        session
            .borrow_mut()
            .handle(bytes)
            .map_or(std::ptr::null(), CStr::as_ptr)
    })
}

#[cfg(test)]
pub(super) struct Harness(pub Screen);
#[cfg(test)]
impl Harness {
    pub fn find(&self, key: &str) -> Option<Control> {
        view(&self.0).1.0.into_iter().find(|c| c.key == key)
    }
    pub fn click(&mut self, key: &str) {
        self.find(key).expect(key).press.unwrap()(&mut self.0, &mut Effect::default());
    }
    pub fn update(&mut self, f: impl FnOnce(&mut Screen, &mut Effect)) {
        f(&mut self.0, &mut Effect::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session(action: Action) -> (Session, Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut screen = Screen::new();
        screen.smoke = false;
        screen.signed_in = true;
        screen.sender = Some(sender);
        screen.select(action);
        let mut session = Session {
            screen,
            revision: 0,
            form: Form::default(),
            buffer: CString::default(),
        };
        session.handle(b"").unwrap();
        (session, jobs)
    }
    #[test]
    fn redraw_identity_survives_validation_but_not_reselection() {
        let (mut host, jobs) = session(Action::Edit);
        let token = host.screen.form_id;
        host.screen.fields[1] = Field::new("edited");
        host.screen.submit(Action::Edit);
        assert_eq!(jobs.try_recv().unwrap().fields[1], "edited");
        host.screen.receive(Err("invalid".into()));
        assert!(host.screen.failed);
        assert_eq!(host.screen.form_id, token);
        assert_eq!(host.screen.fields[1].text, "edited");
        host.screen.select(Action::Edit);
        assert_ne!(host.screen.form_id, token);
        assert!(host.screen.fields[1].text.is_empty());
        assert!(!host.screen.failed);
    }

    #[test]
    fn host_can_only_activate_a_current_control_with_its_current_fields() {
        let (mut host, jobs) = session(Action::Search);
        let index = host
            .form
            .0
            .iter()
            .position(|c| c.key == "run-Search")
            .unwrap();
        let event = serde_json::to_vec(
            &json!({"revision":1,"press":index,"fields":{"0":"abc","20":"injected"}}),
        )
        .unwrap();
        assert!(host.handle(&event).is_some());
        assert_eq!(jobs.try_recv().unwrap().fields, ["abc"]);
        host.screen.receive(Ok(json!([])));
        assert!(host.handle(&event).is_none());
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn review_token_and_bound_document_ids_stay_inside_rust() {
        let (mut host, jobs) = session(Action::ReviewTerms);
        host.screen.fields[0] = Field::new("private-document");
        host.screen.fields[1] = Field::new("private-pdf");
        host.screen.fields[2] = Field::new("selected");
        host.screen.result = json!({"token":"private-token","terms":{}});
        let (_, form) = view(&host.screen);
        let encoded = serde_json::to_string(&form).unwrap();
        assert!(!encoded.contains("private-"));
        assert!(!encoded.contains("run-ConfirmTerms"));
        host.form = form;
        let check = host.form.0.iter().position(|c| c.kind == "check").unwrap();
        let payload = json!({"revision":1,"press":check,"fields":{"0":"replacement"}});
        host.handle(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert!(jobs.try_recv().is_err());
        let index = host
            .form
            .0
            .iter()
            .position(|c| c.key == "run-ConfirmTerms")
            .unwrap();
        host.handle(&serde_json::to_vec(&json!({"revision":2,"press":index})).unwrap())
            .unwrap();
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.review.as_deref(), Some("private-token"));
        assert_eq!(job.fields[0], "private-document");
        assert!(job.consent);
    }

    #[test]
    fn revoked_worker_cannot_deliver_a_late_review_or_reuse_a_form() {
        let (mut host, jobs) = session(Action::ReviewTerms);
        let (tx, rx) = mpsc::channel();
        host.screen.replies = Some(rx);
        host.screen.account = "private-account".into();
        host.screen.title = "private-title".into();
        host.screen.paths.push("private-path".into());
        host.screen.render = json!({"name":"private-media"});
        host.screen.result = json!({"token":"private-review"});
        host.screen.consent = true;
        tx.send((None, Ok(json!({"title":"private-late"}))))
            .unwrap();
        host.screen
            .revoked
            .store(true, std::sync::atomic::Ordering::Release);
        let answer = host
            .handle(br#"{"revision":1,"press":0}"#)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(!answer.contains("private-") && !answer.contains("ConfirmTerms"));
        assert!(!host.screen.signed_in && !host.screen.consent && host.screen.paths.is_empty());
        assert!(host.screen.render.is_null() && host.screen.result.is_null());
        assert!(jobs.try_recv().is_err() && tx.send((None, Ok(Value::Null))).is_err());
    }
}
