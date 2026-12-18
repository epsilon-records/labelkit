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
    // The delivery fields an ERN import does not fill are each named.
    for field in [
        "label.ddex_party_id",
        "release.original_release_date",
        "release.deal_territories",
        "release.deal_start_date",
        "release.deal_commercial_models",
    ] {
        assert!(paths.contains(&field), "{field} not named: {paths:?}");
    }
    assert_eq!(
        paths.iter().filter(|p| p.ends_with(".p_line_text")).count(),
        2
    );
    assert_eq!(
        paths.iter().filter(|p| p.ends_with(".c_line_text")).count(),
        2
    );

    // Fill in the gaps the way the app does: one field at a time.
    cat.update_release(&id, "catalog_number", None).unwrap();
    cat.set_label_dpid(&release.label_id, Some("PADPIDA0000000001A"))
        .unwrap();
    for (field, value) in [
        ("original_release_date", "2027-01-15"),
        ("deal_territories", "nl, be de"),
        ("deal_start_date", "2027-01-15"),
        ("deal_commercial_models", "download streaming"),
    ] {
        cat.update_release(&id, field, Some(value)).unwrap();
    }
    let detail = cat.release_detail(&id).unwrap();
    for t in &detail.tracks {
        for (field, value) in [
            ("p_line_year", "2026"),
            ("p_line_text", "2026 Fictional Tone Records"),
            ("c_line_year", "2026"),
            ("c_line_text", "2026 Fictional Tone Records"),
        ] {
            cat.update_recording(&t.recording.id, field, Some(value))
                .unwrap();
        }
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
    let cover = cat.attach(Owner::Release(&id), "artwork", &art).unwrap();
    assert_eq!(
        (cover.width, cover.height, cover.format.as_deref()),
        (Some(3000), Some(3000), Some("JPEG"))
    );
    let stored = cat.asset(Owner::Release(&id), "artwork").unwrap().unwrap();
    assert_eq!(stored, cover);

    let list = check(&cat, &id).unwrap();
    assert_eq!(blocking(&list), 0, "{list:#?}");
    assert!(list.is_empty(), "{list:#?}");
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
    assert!(xml.contains("<OriginalReleaseDate>2027-01-15</OriginalReleaseDate>"));
    // The same message without indentation, to read nested elements in order.
    let flat: String = xml.lines().map(str::trim).collect();
    assert!(flat.contains(
        "</ResourceId><PLine><Year>2026</Year><PLineText>2026 Fictional Tone Records</PLineText></PLine></SoundRecordingEdition>"
    ));
    assert!(flat.contains(
        "<DealTerms><TerritoryCode>NL</TerritoryCode><TerritoryCode>BE</TerritoryCode><TerritoryCode>DE</TerritoryCode><ValidityPeriod>"
    ));
    assert!(xml.contains("<StartDate>2027-01-15</StartDate>"));
    assert_eq!(xml.matches("<Deal>").count(), 2);
    for code in [
        "<CommercialModelType>SubscriptionModel</CommercialModelType>",
        "<CommercialModelType>AdvertisementSupportedModel</CommercialModelType>",
        "<UseType>OnDemandStream</UseType>",
        "<UseType>NonInteractiveStream</UseType>",
        "<CommercialModelType>PayAsYouGoModel</CommercialModelType>",
        "<UseType>PermanentDownload</UseType>",
    ] {
        assert!(xml.contains(code), "{code}");
    }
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
        ("original_release_date", "2027-02-05"),
        ("deal_territories", "Worldwide"),
        ("deal_start_date", "2027-02-05"),
        ("deal_commercial_models", "streaming"),
    ] {
        cat.update_release(&id, field, Some(value)).unwrap();
    }
    for (field, value) in [
        ("display_artist_name", "Lanthorn"),
        ("parental_warning", "NotExplicit"),
        ("recording_type", "MusicalWorkSoundRecording"),
        ("duration_ms", "5:40"),
        ("p_line_year", "2027"),
        ("p_line_text", "2027 Fictional Tone Records"),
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
    // A formerly exportable release must fail if an entire group of delivery fields is cleared.
    let mut incomplete = Snapshot::load(&cat, &id).unwrap();
    let r = &mut incomplete.release;
    r.original_release_date = None;
    r.deal_territories = None;
    r.deal_start_date = None;
    r.deal_commercial_models = None;
    r.p_line_year = None;
    r.p_line_text = None;
    r.c_line_year = None;
    r.c_line_text = None;
    incomplete.recordings[0].p_line_year = None;
    incomplete.recordings[0].p_line_text = None;
    let blocked = generate(
        &incomplete,
        &ctx,
        datetime!(2026-12-10 20:00 UTC),
        "m-incomplete",
    );
    assert!(blocked.xml.is_none());
    let paths: Vec<_> = blocked.findings.iter().map(|f| f.path.as_str()).collect();
    for path in [
        "release.original_release_date",
        "release.deal_territories",
        "release.deal_start_date",
        "release.deal_commercial_models",
        "release.p_line_text",
        "release.c_line_text",
        &format!("recordings.{rec}.p_line_text"),
    ] {
        assert!(paths.contains(&path), "{path} absent from {paths:?}");
    }
    assert_eq!(paths.len(), 7);

    let xml = export.xml.unwrap();
    assert!(!xml.contains("ResourceGroupType"));
    assert!(xml.contains("<ReleaseType>Single</ReleaseType>"));
    assert!(xml.contains("<Duration>PT340S</Duration>"));
    assert!(xml.contains("<TerritoryCode>Worldwide</TerritoryCode>"));
    assert_eq!(xml.matches("<Deal>").count(), 1);
    assert!(!xml.contains("PayAsYouGoModel"));
    if let Ok(dir) = std::env::var("ERN_FIXTURE_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Path::new(&dir).join("desktop-single.xml"), &xml).unwrap();
    }
}

#[test]
fn readiness_points_to_the_invalid_title_or_version() {
    let cat = Catalogue::open_in_memory("tester").unwrap();
    let label = cat.ensure_label("Fictional Tone Records").unwrap();
    let id = cat
        .create_release(&label, "4006381333931", "Ferrous", "single")
        .unwrap();
    let rec = cat.add_track(&id, "ZZX9T2600010", "Ferrous", 1).unwrap();
    for (field, other) in [("version_title", "title"), ("title", "version_title")] {
        cat.update_release(&id, field, Some("bad\u{1}text"))
            .unwrap();
        cat.update_recording(&rec, field, Some("bad\u{1}text"))
            .unwrap();
        let list = check(&cat, &id).unwrap();
        for prefix in ["release".to_string(), format!("recordings.{rec}")] {
            assert!(list.iter().any(|m| m.path == format!("{prefix}.{field}")));
            assert!(!list.iter().any(|m| m.path == format!("{prefix}.{other}")));
        }
        cat.update_release(&id, field, Some("Ferrous")).unwrap();
        cat.update_recording(&rec, field, Some("Ferrous")).unwrap();
    }
}

#[test]
fn delivery_fields_round_trip_and_readiness_names_each_missing_one() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("catalogue.db");
    let (release_id, recording_id) = {
        let cat = Catalogue::open(&file, "tester").unwrap();
        let label = cat.ensure_label("Fictional Tone Records").unwrap();
        let id = cat
            .create_release(&label, "4006381333931", "Ferrous", "single")
            .unwrap();
        let rec = cat.add_track(&id, "ZZX9T2600010", "Ferrous", 1).unwrap();

        let paths = |cat: &Catalogue| -> Vec<String> {
            check(cat, &id)
                .unwrap()
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        let before = paths(&cat);
        let rec_p = format!("recordings.{rec}.p_line_text");
        let rec_c = format!("recordings.{rec}.c_line_text");
        let fields = [
            "label.ddex_party_id",
            "release.original_release_date",
            "release.p_line_text",
            "release.c_line_text",
            "release.deal_territories",
            "release.deal_start_date",
            "release.deal_commercial_models",
            rec_p.as_str(),
            rec_c.as_str(),
        ];
        for f in fields {
            assert!(before.iter().any(|p| p == f), "{f} not named: {before:?}");
        }
        // The recording's © line is worth a look, not a blocker: ERN has nowhere to put it.
        let list = check(&cat, &id).unwrap();
        let c = list.iter().find(|m| m.path == rec_c).unwrap();
        assert_eq!(c.level, labelkit_core::checks::Level::Warning);

        // Each one goes away once it is filled in.
        cat.set_label_dpid(&label, Some("PADPIDA0000000001A"))
            .unwrap();
        for (field, value) in [
            ("original_release_date", "2026-03-01"),
            ("p_line_year", "2026"),
            ("p_line_text", "2026 Fictional Tone Records"),
            ("c_line_year", "2026"),
            ("c_line_text", "2026 Fictional Tone Records"),
            ("deal_territories", "worldwide"),
            ("deal_start_date", "2027-02-05"),
            ("deal_commercial_models", "streaming, download"),
        ] {
            cat.update_release(&id, field, Some(value)).unwrap();
        }
        for (field, value) in [
            ("p_line_year", "2025"),
            ("p_line_text", "2025 Lanthorn"),
            ("c_line_year", "2025"),
            ("c_line_text", "2025 Lanthorn"),
        ] {
            cat.update_recording(&rec, field, Some(value)).unwrap();
        }
        let after = paths(&cat);
        for f in fields {
            assert!(!after.iter().any(|p| p == f), "{f} still named: {after:?}");
        }
        (id, rec)
    };

    // Everything survives closing and reopening the catalogue file.
    let cat = Catalogue::open(&file, "tester").unwrap();
    let r = cat.release(&release_id).unwrap();
    assert_eq!(r.original_release_date.as_deref(), Some("2026-03-01"));
    assert_eq!(r.release_date, None);
    assert_eq!(
        (r.p_line_year, r.p_line_text.as_deref()),
        (Some(2026), Some("2026 Fictional Tone Records"))
    );
    assert_eq!(
        (r.c_line_year, r.c_line_text.as_deref()),
        (Some(2026), Some("2026 Fictional Tone Records"))
    );
    assert_eq!(r.deal_territories.as_deref(), Some("Worldwide"));
    assert_eq!(r.deal_start_date.as_deref(), Some("2027-02-05"));
    assert_eq!(
        r.deal_commercial_models.as_deref(),
        Some("streaming download")
    );
    let rec = cat.recording(&recording_id).unwrap();
    assert_eq!(
        (rec.p_line_year, rec.p_line_text.as_deref()),
        (Some(2025), Some("2025 Lanthorn"))
    );
    assert_eq!(
        (rec.c_line_year, rec.c_line_text.as_deref()),
        (Some(2025), Some("2025 Lanthorn"))
    );
    let label = cat.label(&r.label_id).unwrap();
    assert_eq!(label.ddex_party_id.as_deref(), Some("PADPIDA0000000001A"));

    // Bad values are refused, and clearing a deal field brings its name back.
    assert!(
        cat.update_release(&release_id, "deal_territories", Some("Worldwide NL"))
            .is_err()
    );
    assert!(
        cat.update_release(&release_id, "deal_territories", Some("Netherlands"))
            .is_err()
    );
    // ZZ has the shape of a country code but is not an assigned one.
    assert!(
        cat.update_release(&release_id, "deal_territories", Some("zz"))
            .is_err()
    );
    assert!(
        cat.update_release(&release_id, "deal_territories", Some("nl ZZ"))
            .is_err()
    );
    assert!(
        cat.update_release(&release_id, "deal_commercial_models", Some("rental"))
            .is_err()
    );
    assert!(
        cat.update_recording(&recording_id, "p_line_year", Some("25"))
            .is_err()
    );
    cat.update_release(&release_id, "deal_start_date", None)
        .unwrap();
    let list = check(&cat, &release_id).unwrap();
    assert!(list.iter().any(|m| m.path == "release.deal_start_date"));
}

#[test]
fn a_partial_deal_or_half_a_recording_line_blocks_the_export_by_name() {
    let cat = Catalogue::open_in_memory("tester").unwrap();
    let label = cat.ensure_label("Fictional Tone Records").unwrap();
    let id = cat
        .create_release(&label, "4006381333931", "Ferrous", "single")
        .unwrap();
    let rec = cat.add_track(&id, "ZZX9T2600010", "Ferrous", 1).unwrap();
    cat.update_release(&id, "deal_territories", Some("NL"))
        .unwrap();
    cat.update_recording(&rec, "p_line_year", Some("2027"))
        .unwrap();
    let ctx = ErnContext {
        sender_dpid: "PADPIDA0000000001A".into(),
        recipient_dpid: "PADPIDA0000000002B".into(),
    };
    let export = generate(
        &Snapshot::load(&cat, &id).unwrap(),
        &ctx,
        datetime!(2026-12-10 20:00 UTC),
        "m-4",
    );
    assert!(export.xml.is_none());
    let paths: Vec<_> = export.findings.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"release.deal_start_date"), "{paths:?}");
    assert!(
        paths.contains(&"release.deal_commercial_models"),
        "{paths:?}"
    );
    assert!(!paths.contains(&"release.deal_territories"), "{paths:?}");
    let rec_p = format!("recordings.{rec}.p_line_text");
    assert!(paths.contains(&rec_p.as_str()), "{paths:?}");
}

#[test]
fn an_unassigned_territory_code_blocks_the_export() {
    let cat = Catalogue::open_in_memory("tester").unwrap();
    let label = cat.ensure_label("Fictional Tone Records").unwrap();
    let id = cat
        .create_release(&label, "4006381333931", "Ferrous", "single")
        .unwrap();
    cat.add_track(&id, "ZZX9T2600010", "Ferrous", 1).unwrap();
    for (field, value) in [
        ("deal_territories", "nl"),
        ("deal_start_date", "2027-02-05"),
        ("deal_commercial_models", "streaming"),
    ] {
        cat.update_release(&id, field, Some(value)).unwrap();
    }
    let ctx = ErnContext {
        sender_dpid: "PADPIDA0000000001A".into(),
        recipient_dpid: "PADPIDA0000000002B".into(),
    };
    let mut snapshot = Snapshot::load(&cat, &id).unwrap();
    assert_eq!(snapshot.release.deal_territories.as_deref(), Some("NL"));
    let territory_findings = |s: &Snapshot| {
        generate(s, &ctx, datetime!(2026-12-10 20:00 UTC), "m-5")
            .findings
            .into_iter()
            .filter(|f| f.path == "release.deal_territories")
            .count()
    };
    assert_eq!(territory_findings(&snapshot), 0);
    // A value that reached the file some other way is still refused at export.
    snapshot.release.deal_territories = Some("NL ZZ".into());
    assert_eq!(territory_findings(&snapshot), 1);
}
