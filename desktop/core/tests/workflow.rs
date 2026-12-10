//! The whole desktop workflow on a fictional catalogue: import an ERN message, fill in what is
//! missing, attach a master and artwork, see nothing left to do, export ERN 4.3.2 and read the
//! export back. Set ERN_FIXTURE_DIR to keep the exported XML for the official schema check in CI.

use std::path::Path;

use labelkit_core::ern_export::{ErnContext, Snapshot, generate};
use labelkit_core::readiness::{blocking, check};
use labelkit_core::{Catalogue, Owner, ern_import};
use time::macros::datetime;

const ALBUM: &str = include_str!("fixtures/two-disc-album.xml");

fn write_wav(path: &Path, seconds: u32) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..44_100 * seconds {
        let v = (0.3
            * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 44_100.0).sin()
            * 8_388_607.0) as i32;
        w.write_sample(v).unwrap();
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
}

#[test]
fn import_plan_reads_everything_the_catalogue_holds() {
    let plan = ern_import::parse(&[("album.xml".into(), ALBUM.into())]);
    assert!(!plan.has_errors(), "{:?}", plan.issues);
    assert_eq!(plan.labels, ["Fictional Tone Records"]);
    let release = &plan.releases["036000291452"];
    assert_eq!(release.release_type, "album");
    assert_eq!(release.release_date.as_deref(), Some("2027-01-15"));
    assert_eq!(release.original_release_date, None);
    assert_eq!(release.catalog_number.as_deref(), Some("FTR001"));
    assert_eq!(
        release.p_line,
        Some((Some(2026), "2026 Fictional Tone Records".into()))
    );
    assert_eq!(release.subgenre.as_deref(), Some("Techno"));
    assert_eq!(release.metadata_language.as_deref(), Some("en"));
    assert_eq!(release.tracks.len(), 2);
    assert_eq!((release.tracks[1].disc, release.tracks[1].position), (2, 1));

    let first = &plan.recordings["ZZX9T2600001"];
    assert_eq!(first.duration_ms, Some(376_000));
    assert_eq!(
        first.display_artist_name.as_deref(),
        Some("Rook Sable & Lanthorn")
    );
    assert_eq!(first.ai_use.as_deref(), Some("none"));
    let roles: Vec<_> = first
        .credits
        .iter()
        .map(|c| (c.name.as_str(), c.role.as_str()))
        .collect();
    assert_eq!(
        roles,
        [
            ("Rook Sable", "main"),
            ("Lanthorn", "featured"),
            ("Mira Okon", "mastering")
        ]
    );
    let second = &plan.recordings["ZZX9T2600002"];
    assert_eq!(second.metadata_language.as_deref(), Some("nl"));
    assert_eq!(second.version_title.as_deref(), Some("Night Version"));
    assert_eq!(second.duration_ms, Some(422_500));
    assert_eq!(plan.parties.len(), 3);

    let warnings: Vec<_> = plan.issues.iter().map(|i| i.message.as_str()).collect();
    for expected in [
        "album.xml: NewReleaseMessage/DealList[1] was not imported.",
        "album.xml: NewReleaseMessage/PartyList[1]/Party[4]/PartyId[1] was not imported.",
        "album.xml: NewReleaseMessage/ReleaseList[1]/Release[1]/ReleaseDate[1]/@ApplicableTerritoryCode was not imported.",
        "album.xml: Unsupported credit role Lyricist for Mira Okon.",
        "album.xml: OriginalReleaseDate 2027 has partial precision and was not imported.",
    ] {
        assert!(
            warnings.contains(&expected),
            "missing {expected}\n{warnings:#?}"
        );
    }
}

#[test]
fn a_bad_document_leaves_the_plan_as_it_was() {
    let broken = ALBUM.replace("ZZX9T2600002", "BAD");
    let plan = ern_import::parse(&[
        ("good.xml".into(), ALBUM.into()),
        (
            "broken.xml".into(),
            broken.replace("0036000291452", "4006381333931"),
        ),
    ]);
    assert_eq!(plan.releases.len(), 1);
    let errors: Vec<_> = plan.issues.iter().filter(|i| i.level == "error").collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "broken.xml: Expected exactly one valid current ISRC for A2."
    );
}

#[test]
fn import_fill_attach_export_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalogue::open(&dir.path().join("catalogue.db"), "tester").unwrap();
    let plan = ern_import::parse(&[("album.xml".into(), ALBUM.into())]);
    let summary = ern_import::apply(&cat, &plan).unwrap();
    assert_eq!((summary.releases_added, summary.recordings_added), (1, 2));
    // Importing again changes nothing.
    let again = ern_import::apply(&cat, &plan).unwrap();
    assert_eq!(
        (
            again.releases_added,
            again.releases_existing,
            again.recordings_existing
        ),
        (0, 1, 2)
    );

    let release = cat.release_by_upc("036000291452").unwrap().unwrap();
    let id = release.id.clone();
    let list = check(&cat, &id).unwrap();
    let paths: Vec<_> = list.iter().map(|m| m.path.as_str()).collect();
    assert!(paths.contains(&"release.catalog_number"), "{paths:?}");
    assert!(paths.contains(&"release.artwork"));
    assert_eq!(paths.iter().filter(|p| p.ends_with(".master")).count(), 2);

    // Fill in the gaps the way the app does: one field at a time.
    cat.update_release(&id, "catalog_number", None).unwrap();
    let detail = cat.release_detail(&id).unwrap();
    for t in &detail.tracks {
        let wav = dir.path().join(format!("{}.wav", t.recording.isrc));
        write_wav(&wav, 3);
        let asset = cat
            .attach(Owner::Recording(&t.recording.id), "master", &wav)
            .unwrap();
        // The catalogue's duration differs from the 3 s test file: flagged, not overwritten.
        assert!(
            asset
                .report
                .findings
                .iter()
                .any(|f| f.code == "master.duration")
        );
        cat.update_recording(&t.recording.id, "duration_ms", Some("0:03"))
            .unwrap();
        cat.attach(Owner::Recording(&t.recording.id), "master", &wav)
            .unwrap();
    }
    let art = dir.path().join("cover.jpg");
    image::RgbImage::from_pixel(3000, 3000, image::Rgb([20, 20, 24]))
        .save(&art)
        .unwrap();
    cat.attach(Owner::Release(&id), "artwork", &art).unwrap();

    let list = check(&cat, &id).unwrap();
    assert_eq!(blocking(&list), 0, "{list:#?}");
    assert_eq!(cat.releases("glass").unwrap()[0].missing, 0);

    let snapshot = Snapshot::load(&cat, &id).unwrap();
    let blocked = generate(
        &snapshot,
        &ErnContext::default(),
        datetime!(2026-12-10 20:00 UTC),
        "m-1",
    );
    assert!(blocked.xml.is_none());
    assert_eq!(blocked.findings.len(), 2);

    let ctx = ErnContext {
        sender_dpid: "PADPIDA0000000001A".into(),
        recipient_dpid: "PADPIDA0000000002B".into(),
    };
    let export = generate(
        &snapshot,
        &ctx,
        datetime!(2026-12-10 20:00:00.123 UTC),
        "m-2",
    );
    let xml = export.xml.expect("export");
    assert!(
        xml.contains("<MessageCreatedDateTime>2026-12-10T20:00:00.123Z</MessageCreatedDateTime>")
    );
    assert!(xml.contains("<DisplayArtistName>Rook Sable &amp; Lanthorn</DisplayArtistName>"));
    assert!(xml.contains("<ResourceGroup ResourceGroupType=\"Component\">"));
    assert!(xml.contains("<PLineText>2026 Fictional Tone Records</PLineText>"));
    assert!(xml.contains("<ContainsAI>None</ContainsAI>"));
    assert!(xml.contains("<Duration>PT3S</Duration>"));
    assert!(xml.contains("<Value>MasteringEngineer</Value>"));
    if let Ok(dir) = std::env::var("ERN_FIXTURE_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Path::new(&dir).join("desktop-two-disc-album.xml"), &xml).unwrap();
    }

    // The export reads back into the same release.
    let back = ern_import::parse(&[("export.xml".into(), xml)]);
    assert!(!back.has_errors(), "{:?}", back.issues);
    let r = &back.releases["036000291452"];
    assert_eq!(r.title, "Glasshouse");
    assert_eq!(r.release_date.as_deref(), Some("2027-01-15"));
    assert_eq!(
        r.c_line,
        Some((Some(2026), "2026 Fictional Tone Records".into()))
    );
    assert_eq!(r.tracks.len(), 2);
    assert_eq!(
        back.recordings["ZZX9T2600002"].metadata_language.as_deref(),
        Some("nl")
    );
    assert_eq!(back.recordings["ZZX9T2600001"].credits.len(), 3);
}

#[test]
fn a_single_disc_release_built_by_hand_exports() {
    let cat = Catalogue::open_in_memory("tester").unwrap();
    let label = cat.ensure_label("Fictional Tone Records").unwrap();
    let id = cat
        .create_release(&label, "4006381333931", "Ferrous", "single")
        .unwrap();
    let rec = cat.add_track(&id, "ZZX9T2600010", "Ferrous", 1).unwrap();
    for (field, value) in [
        ("display_artist_name", "Lanthorn"),
        ("metadata_language", "en"),
        ("parental_warning", "NotExplicit"),
        ("genre", "Electronic"),
        ("release_date", "2027-02-05"),
        ("p_line_year", "2027"),
        ("p_line_text", "2027 Fictional Tone Records"),
        ("c_line_year", "2027"),
        ("c_line_text", "2027 Fictional Tone Records"),
    ] {
        cat.update_release(&id, field, Some(value)).unwrap();
    }
    for (field, value) in [
        ("display_artist_name", "Lanthorn"),
        ("parental_warning", "NotExplicit"),
        ("recording_type", "MusicalWorkSoundRecording"),
        ("duration_ms", "5:40"),
    ] {
        cat.update_recording(&rec, field, Some(value)).unwrap();
    }
    cat.add_credit(Owner::Release(&id), "Lanthorn", "main", true)
        .unwrap();
    cat.add_credit(Owner::Recording(&rec), "Lanthorn", "main", true)
        .unwrap();
    cat.add_credit(Owner::Recording(&rec), "Rook Sable", "remixer", true)
        .unwrap();

    let ctx = ErnContext {
        sender_dpid: "PADPIDA0000000001A".into(),
        recipient_dpid: "PADPIDA0000000002B".into(),
    };
    let export = generate(
        &Snapshot::load(&cat, &id).unwrap(),
        &ctx,
        datetime!(2026-12-10 20:00 UTC),
        "m-3",
    );
    assert!(export.findings.is_empty(), "{:#?}", export.findings);
    let xml = export.xml.unwrap();
    assert!(!xml.contains("ResourceGroupType"));
    assert!(xml.contains("<ReleaseType>Single</ReleaseType>"));
    assert!(xml.contains("<Duration>PT340S</Duration>"));
    if let Ok(dir) = std::env::var("ERN_FIXTURE_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Path::new(&dir).join("desktop-single.xml"), &xml).unwrap();
    }
}
