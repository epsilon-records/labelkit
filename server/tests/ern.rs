use labelkit_server::ern::{Header, Snapshot};
use serde_json::{Value, json};
use std::fs;
use time::macros::datetime;

const TENANT: &str = "00000000-0000-7000-8000-000000000001";
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/release.json")).unwrap()
}
fn generate(value: Value) -> Result<String, Box<dyn std::error::Error>> {
    let snapshot: Snapshot = serde_json::from_value(value)?;
    Ok(snapshot.generate(
        TENANT,
        &Header {
            sender_dpid: "PADPIDATESTONLY",
            recipient_dpid: "PADPIDATESTRECIPIENT",
            message_id: "mapping-fixture",
            created: datetime!(2026-11-17 13:00 +1),
        },
    )?)
}

#[test]
fn reference_message() {
    let xml = generate(fixture()).unwrap();
    for expected in [
        "<!--Development export — not for delivery-->",
        "<MessageControlType>TestMessage</MessageControlType>",
        "<MessageCreatedDateTime>2026-11-17T12:00:00.000Z</MessageCreatedDateTime>",
        "<Duration>PT1.001S</Duration>",
        "<DisplayTitleText>Fixture &amp; &lt;sound&gt; (Test version)</DisplayTitleText>",
        "<ReleaseResourceReference>A00000000-0000-7000-8000-000000000004</ReleaseResourceReference>",
    ] {
        assert!(xml.contains(expected), "{expected}");
    }
    assert!(!xml.contains("DealList"));
}

#[test]
fn reject_invalid_or_unmapped_facts() {
    for (path, bad) in [
        ("/release/genre", Value::Null),
        ("/release/metadataLanguage", json!("en-1234")),
        ("/release/releaseDate", json!("2026-02-29")),
        ("/release/type", json!("compilation")),
        ("/release/title", json!("bad\u{0}")),
        ("/label/name", json!(" ")),
        ("/recordings/0/durationMs", json!(0)),
        ("/recordings/0/isrc", json!("invalid")),
        ("/recordings/0/parentalWarning", Value::Null),
        ("/credits/0/approvedAt", Value::Null),
        ("/credits/1/role", json!("writer")),
        ("/tracks/0/recordingId", json!("unknown")),
        ("/tracks", json!([])),
        ("/rights", json!([{}])),
        ("/writers", json!([{}])),
    ] {
        let mut s = fixture();
        *s.pointer_mut(path).unwrap() = bad;
        assert!(generate(s).is_err(), "{path}");
    }
}

#[test]
fn tenant_checked_on_every_row() {
    let mut s = fixture();
    let work = "00000000-0000-7000-8000-000000000008";
    s["works"] = json!([{"id":work,"orgId":TENANT,"iswc":"T1234567890"}]);
    s["workLinks"] =
        json!([{"orgId":TENANT,"compositionId":work,"recordingId":s["recordings"][0]["id"]}]);
    assert!(
        generate(s.clone())
            .unwrap()
            .contains("<ISWC>T1234567890</ISWC>")
    );
    for prefix in [
        "",
        "/label",
        "/release",
        "/parties/0",
        "/credits/0",
        "/recordings/0",
        "/tracks/0",
        "/works/0",
        "/workLinks/0",
    ] {
        let mut bad = s.clone();
        bad.pointer_mut(prefix).unwrap()["orgId"] = json!("another");
        assert!(generate(bad).is_err(), "{prefix}");
    }
}

#[test]
fn escaped_text_and_contributor_role() {
    let mut s = fixture();
    s["label"]["name"] = json!("&amp; <tag> \"quoted\"\r");
    let mut credit = s["credits"][1].clone();
    credit["id"] = json!("00000000-0000-7000-8000-000000000009");
    credit["role"] = json!("producer");
    s["credits"].as_array_mut().unwrap().push(credit.clone());
    let error = generate(s.clone()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("generic Producer is unsupported by AVS 12")
    );
    s["credits"].as_array_mut().unwrap().pop();
    for (n, role) in ["remixer", "composer", "mixer", "mastering"]
        .iter()
        .enumerate()
    {
        credit["id"] = json!(format!("00000000-0000-7000-8000-00000000001{n}"));
        credit["role"] = json!(role);
        s["credits"].as_array_mut().unwrap().push(credit.clone());
    }
    let xml = generate(s).unwrap();
    assert!(xml.contains("&amp;amp; &lt;tag&gt; &quot;quoted&quot;&#13;"));
    for value in ["Remixer", "Composer", "MixingEngineer", "MasteringEngineer"] {
        assert!(xml.contains(&format!("<Value>{value}</Value>")));
    }
    if let Some(dir) = std::env::var_os("ERN_FIXTURE_DIR") {
        fs::write(
            std::path::Path::new(&dir).join("server-contributor.xml"),
            xml,
        )
        .unwrap();
    }
}

#[test]
fn render_typescript_mapping_fixtures_for_schema_ci() {
    let Some(dir) = std::env::var_os("ERN_FIXTURE_DIR") else {
        return;
    };
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.starts_with("mapping-") && path.extension().unwrap() == "json" {
            let input = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let xml = generate(input).unwrap_or_else(|e| panic!("{name}: {e}"));
            fs::write(path.with_file_name(format!("server-{name}.xml")), xml).unwrap();
            count += 1;
        }
    }
    assert!(count > 0);
}

#[test]
fn rejects_bad_headers_and_duplicate_positions() {
    let snapshot: Snapshot = serde_json::from_value(fixture()).unwrap();
    let mut header = Header {
        sender_dpid: "bad",
        recipient_dpid: "PADPIDATESTRECIPIENT",
        message_id: "test",
        created: datetime!(2026-11-17 12:00 UTC),
    };
    assert!(snapshot.generate(TENANT, &header).is_err());
    header.sender_dpid = "PADPIDATESTONLY";
    header.message_id = "\u{0}";
    assert!(snapshot.generate(TENANT, &header).is_err());
    let mut duplicate = fixture();
    let track = duplicate["tracks"][0].clone();
    duplicate["tracks"].as_array_mut().unwrap().push(track);
    assert!(generate(duplicate).is_err());
}
