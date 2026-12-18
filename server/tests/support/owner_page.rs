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
    let page = open(host);
    assert!(!page.html().contains("object_key"));
    assert!(page.html().contains("Fixture &amp; &lt;sound&gt;"));
    host.domain = "two.invalid";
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
