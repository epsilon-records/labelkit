use super::*;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use test_host::{OwnerPage, TestHost};

fn submit(
    page: OwnerPage,
    host: &mut TestHost<'_>,
    cookie: &str,
    fields: &[(&str, &str)],
) -> Result<OwnerPage, StorageError> {
    let html = page.html();
    let token = html
        .split_once("name=\"page\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let pairs = std::iter::once(("page", token))
        .chain(fields.iter().copied())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    page.submit(host, cookie, pairs, at(0))
}

pub(super) fn exercise(
    host: &mut TestHost<'_>,
    admin: &mut Client,
    cookie: &str,
    other: &str,
    facts: &DeliveryFacts,
) -> JobId {
    let facts = || serde_json::from_value(serde_json::to_value(facts).unwrap()).unwrap();
    let open = |host: &mut TestHost<'_>| host.choose_media(cookie, RELEASE, facts()).unwrap();
    let recording = "20000000-0000-7000-8000-000000000004";
    let desktop = [("cover", "0"), (recording, "1")];
    assert!(
        host.test_status(cookie, RELEASE)
            .unwrap()
            .contains("No test deliveries")
    );
    let page = open(host);
    assert!(!page.html().contains("object_key"));
    assert!(page.html().contains("Fixture &amp; &lt;sound&gt;"));
    host.domain = "two.invalid";
    assert!(host.test_status(other, RELEASE).is_err());
    assert!(host.choose_media(other, RELEASE, facts()).is_err());
    assert!(submit(page, host, other, &desktop).is_err());
    host.domain = "one.invalid";
    for invalid in [
        vec![("cover", "0")],
        vec![(recording, "1")],
        vec![("cover", "0"), (recording, "1"), (recording, "2")],
        vec![("cover", "0"), (recording, "99")],
    ] {
        assert!(submit(open(host), host, cookie, &invalid).is_err());
    }
    let web = submit(
        open(host),
        host,
        cookie,
        &[("cover", "0"), (recording, "2")],
    )
    .unwrap();
    assert!(web.html().contains("Review version 5"));
    assert!(submit(web, host, cookie, &[]).is_err());
    let review = submit(open(host), host, cookie, &desktop).unwrap();
    admin
        .batch_execute("UPDATE app.desktop_uploads SET digest=repeat('a',64) WHERE format='PNG'")
        .unwrap();
    assert!(submit(review, host, cookie, &[("approve", "4")]).is_err());
    media::restore_cover(admin);
    let review = submit(open(host), host, cookie, &desktop).unwrap();
    let approved = submit(review, host, cookie, &[("approve", "4")]).unwrap();
    assert!(submit(approved, host, cookie, &[("confirm", "5")]).is_err());

    let mut page = open(host);
    if std::env::var_os("QUEUE_TEST_BROWSER").is_some() {
        let mut browser = Command::new("node")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .arg("tests/support/owner-page.mjs")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(browser.stdout.take().unwrap()).lines();
        loop {
            writeln!(
                browser.stdin.as_mut().unwrap(),
                "{}",
                serde_json::to_string(&page.html()).unwrap()
            )
            .unwrap();
            if page.job().is_some() {
                break;
            }
            let pairs = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
            page = page.submit(host, cookie, pairs, at(0)).unwrap();
        }
        assert!(browser.wait().unwrap().success());
    } else {
        page = submit(page, host, cookie, &desktop).unwrap();
        page = submit(page, host, cookie, &[("approve", "4")]).unwrap();
        page = submit(page, host, cookie, &[("confirm", "4")]).unwrap();
    }
    *page.job().unwrap()
}

pub(super) fn statuses(host: &mut TestHost<'_>, cookie: &str, mut facts: DeliveryFacts) {
    let report = |store: &str, outcome| StoreReport {
        store: StoreId(store.into()),
        outcome,
    };
    let mut q = queue(ORG);
    let fake = FakePartner::default();
    let old = PartnerRef("private-reference".into());
    let pending = q.unconfirmed().unwrap().pop().unwrap();
    let JobState::Unconfirmed { token } = pending.state else {
        panic!()
    };
    assert!(
        q.apply_report(&old, &[report("fake", StoreOutcome::Live)])
            .is_err()
    );
    let html = host.test_status(cookie, RELEASE).unwrap();
    assert!(html.contains("Submission uncertain"));
    assert!(q.retry(pending.id, at(100)).is_err());
    q.reconcile(pending.id, token, Resolution::Accepted(old.clone()))
        .unwrap();
    assert!(
        queue(OTHER)
            .apply_report(&old, &[report("fake", StoreOutcome::Live)])
            .is_err()
    );

    facts.metadata_language = "en".into();
    let draft = CatalogueDraft::load(&mut scoped(host.worker, ORG), RELEASE).unwrap();
    assert_eq!(draft.approve(scoped(host.worker, ORG), &facts).unwrap(), 5);
    let submit = |q: &mut DurableQueue, action, stores: &[&str]| {
        let id = q
            .enqueue(
                Delivery {
                    release_id: RELEASE.into(),
                    version: 5,
                    action,
                    stores: stores.iter().map(|s| StoreId((*s).into())).collect(),
                    ..delivery(ORG)
                },
                at(100),
            )
            .unwrap();
        assert_eq!(send(q, &fake, 100), id);
        let JobState::Accepted(reference) = q.job(id).unwrap().state else {
            panic!()
        };
        reference
    };
    let update = submit(&mut q, Action::Update, &["fake", "<second>"]);
    fake.answer(
        ORG,
        &update.0,
        Ok(vec![
            report(
                "<second>",
                StoreOutcome::Rejected("private-diagnostic".into()),
            ),
            report("unlisted", StoreOutcome::Live),
        ]),
    );
    assert!(q.poll(&fake).unwrap().is_empty());
    let partial = host.test_status(cookie, RELEASE).unwrap();
    let (latest, _) = partial.split_once("<details>").unwrap();
    assert!(latest.contains("Version 5 · Update"));
    assert!(latest.contains("Awaiting store report"));
    assert!(latest.contains("&lt;second&gt;"));
    assert!(latest.contains("Rejected"));
    assert!(!partial.contains("unlisted") && !partial.contains("private-"));

    let removal = submit(&mut q, Action::Takedown, &["fake"]);
    q.apply_report(&removal, &[report("fake", StoreOutcome::TakenDown)])
        .unwrap();
    q.apply_report(&update, &[report("fake", StoreOutcome::Live)])
        .unwrap();
    q.apply_report(&old, &[report("fake", StoreOutcome::Live)])
        .unwrap();
    let before = host.test_status(cookie, RELEASE).unwrap();
    q.apply_report(
        &removal,
        &[
            report("fake", StoreOutcome::TakenDown),
            report("fake", StoreOutcome::Live),
        ],
    )
    .unwrap();
    assert_eq!(before, host.test_status(cookie, RELEASE).unwrap());
    let (latest, history) = before.split_once("<details>").unwrap();
    assert!(latest.contains("Version 5 · Takedown"));
    assert!(latest.contains("Simulated removal"));
    assert!(latest.contains("Rejected"));
    assert!(!latest.contains("Simulated live"));
    assert!(history.contains("Version 4 · New release"));
    assert_eq!(history.matches("Simulated live").count(), 2);
    assert!(!history.contains("private-"));
}
