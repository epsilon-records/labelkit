#[path = "media.rs"]
mod media;
#[cfg(feature = "test-host")]
#[path = "owner_page.rs"]
mod owner_page;
use super::*;

const ORG: &str = "20000000-0000-7000-8000-000000000001";
const OTHER: &str = "30000000-0000-7000-8000-000000000001";
const RELEASE: &str = "20000000-0000-7000-8000-000000000003";

fn scoped<'a>(db: &'a mut Client, pin: &str) -> postgres::Transaction<'a> {
    let mut tx = db.transaction().unwrap();
    tx.query_one(
        "SELECT set_config('app.pinned_org',$1,true),
                set_config('request.jwt.claim.sub','10000000-0000-7000-8000-000000000001',true)",
        &[&pin],
    )
    .unwrap();
    tx
}

fn second_owner(db: &mut Client) -> postgres::Transaction<'_> {
    let mut tx = scoped(db, ORG);
    tx.batch_execute(
        "SELECT set_config('request.jwt.claim.sub','10000000-0000-7000-8000-000000000002',true)",
    )
    .unwrap();
    tx
}

fn enqueue(
    release: &CatalogueRelease,
    tx: postgres::Transaction<'_>,
) -> Result<JobId, StorageError> {
    release.enqueue_test(
        tx,
        &ern::Header {
            sender_dpid: "PADPIDATESTONLY",
            recipient_dpid: "PADPIDATESTRECIPIENT",
            message_id: "catalogue-fixture",
            created: time::macros::datetime!(2026-11-17 12:00 UTC),
        },
        vec![StoreId("fake".into())],
        at(0),
    )
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn pinned_owner_and_current_catalogue_required_until_enqueue() {
    let (config, worker) = database();
    let mut admin = config.connect(NoTls).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../drizzle");
    let journal: serde_json::Value =
        serde_json::from_str(include_str!("../../../drizzle/meta/_journal.json")).unwrap();
    for migration in journal["entries"].as_array().unwrap() {
        let tag = migration["tag"].as_str().unwrap();
        let sql = std::fs::read_to_string(root.join(format!("{tag}.sql"))).unwrap();
        admin
            .batch_execute(&sql)
            .unwrap_or_else(|e| panic!("{tag}: {e:?}"));
    }
    admin
        .batch_execute(include_str!("../../versions.sql"))
        .unwrap();
    admin
        .batch_execute(include_str!("../fixtures/catalogue.sql"))
        .unwrap();
    admin
        .batch_execute(&format!(
            "GRANT labelkit_app TO {worker}; GRANT SELECT, INSERT ON delivery.versions TO {worker}"
        ))
        .unwrap();
    // Translate only JSON keys from the shared fixture to SQL column names.
    let key = regex_lite::Regex::new(r#""([a-zA-Z]+)":"#).unwrap();
    let fixture = key.replace_all(
        include_str!("../fixtures/release.json"),
        |caps: &regex_lite::Captures| {
            caps[0].chars().fold(String::new(), |mut s, c| {
                if c.is_ascii_uppercase() {
                    s.push('_');
                }
                s.push(c.to_ascii_lowercase());
                s
            })
        },
    );
    for prefix in ["20000000-", "30000000-"] {
        admin
            .query_one(
                "SELECT fixture($1::text::jsonb)",
                &[&fixture.replace("00000000-", prefix)],
            )
            .unwrap();
    }
    media::seed(&mut admin);
    let mut db = connection();
    assert!(CatalogueRelease::load(&mut db.transaction().unwrap(), RELEASE).is_err());
    assert!(CatalogueRelease::load(&mut scoped(&mut db, OTHER), RELEASE).is_err());
    let mut facts = DeliveryFacts {
        metadata_language: "en".into(),
        parental_warning: "NotExplicit".into(),
        display_artist_name: "Fixture & Company".into(),
        recordings: Default::default(),
    };
    assert!(CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).is_err());
    let missing = CatalogueDraft::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    let first =
        CatalogueDraft::select(&mut scoped(&mut db, ORG), RELEASE, &media::choices(false)).unwrap();
    assert!(first.approve(scoped(&mut db, ORG), &facts).is_err());
    facts.recordings.insert(
        "20000000-0000-7000-8000-000000000004".into(),
        RecordingFacts {
            metadata_language: Some("en".into()),
            recording_type: "MusicalWorkSoundRecording".into(),
            parental_warning: "NotExplicit".into(),
            display_artist_name: "Fixture & Company".into(),
        },
    );
    assert!(matches!(
        missing.approve(scoped(&mut db, ORG), &facts),
        Err(StorageError::Catalogue)
    ));
    assert!(first.approve(scoped(&mut db, OTHER), &facts).is_err());
    assert_eq!(first.approve(scoped(&mut db, ORG), &facts).unwrap(), 1);
    // The private relation is pinned independently of the catalogue policies.
    assert!(
        scoped(&mut db, OTHER)
            .query("SELECT * FROM delivery.versions", &[])
            .unwrap()
            .is_empty()
    );
    {
        let mut tx = scoped(&mut db, ORG);
        tx.batch_execute("SET LOCAL ROLE labelkit_app").unwrap();
        assert_eq!(
            tx.query("SELECT * FROM delivery.versions", &[])
                .unwrap_err()
                .code(),
            Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE)
        );
    }
    assert!(first.approve(scoped(&mut db, ORG), &facts).is_err());
    db.batch_execute("SET TIME ZONE 'Europe/Amsterdam'")
        .unwrap();
    let draft = CatalogueDraft::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    assert_eq!(draft.approve(scoped(&mut db, ORG), &facts).unwrap(), 1);
    let initial = CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    let mut sessions = config.connect(NoTls).unwrap();
    let cookie = "a".repeat(43);
    let other_cookie = "b".repeat(43);
    for (org, domain, token) in [
        (ORG, "one.invalid", &cookie),
        (OTHER, "two.invalid", &other_cookie),
    ] {
        admin
            .execute(
                "UPDATE orgs SET custom_domain=$1 WHERE id=$2::text::uuid",
                &[&domain, &org],
            )
            .unwrap();
        admin.execute("INSERT INTO label_sessions(id_hash,user_id,org_id,host,expires_at)
            VALUES(encode(sha256(convert_to($1,'UTF8')),'hex'),'10000000-0000-7000-8000-000000000001',$2::text::uuid,$3,now()+interval '1 hour')", &[token,&org,&domain]).unwrap();
    }
    let stale = test_host::TestHost {
        domain: "one.invalid",
        sessions: &mut sessions,
        worker: &mut db,
    }
    .review(&cookie, RELEASE)
    .unwrap();
    assert_eq!(stale.inputs().0, 1);
    facts.metadata_language = "nl".into();
    assert_eq!(draft.approve(scoped(&mut db, ORG), &facts).unwrap(), 2);
    assert!(matches!(
        test_host::TestHost {
            domain: "one.invalid",
            sessions: &mut sessions,
            worker: &mut db,
        }
        .confirm_test_enqueue(&cookie, &stale, 1, at(0)),
        Err(StorageError::Catalogue)
    ));
    assert!(enqueue(&initial, scoped(&mut db, ORG)).is_err());
    let original = CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    let before_revocation = CatalogueDraft::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    assert!(enqueue(&original, scoped(&mut db, OTHER)).is_err());
    admin
        .batch_execute(
            "DELETE FROM memberships WHERE user_id='10000000-0000-7000-8000-000000000001' AND org_id='20000000-0000-7000-8000-000000000001'",
        )
        .unwrap();
    assert!(matches!(
        enqueue(&original, scoped(&mut db, ORG)),
        Err(StorageError::Catalogue)
    ));
    assert!(
        before_revocation
            .approve(scoped(&mut db, ORG), &facts)
            .is_err()
    );
    admin.batch_execute("INSERT INTO memberships(org_id,user_id,role,onboarded_at)
        VALUES ('20000000-0000-7000-8000-000000000001','10000000-0000-7000-8000-000000000001','owner',now())").unwrap();

    for (change, restore) in [
        (
            "UPDATE masters SET status='verifying'",
            "UPDATE masters SET status='ready'",
        ),
        (
            "UPDATE masters SET claimed_sha256=NULL",
            "UPDATE masters SET claimed_sha256=sha256",
        ),
        (
            "UPDATE masters SET size_bytes=size_bytes+1",
            "UPDATE masters SET size_bytes=size_bytes-1",
        ),
        (
            "UPDATE masters SET org_id='30000000-0000-7000-8000-000000000001',recording_id='30000000-0000-7000-8000-000000000004',object_key=replace(object_key,'20000000-','30000000-')",
            "UPDATE masters SET org_id='20000000-0000-7000-8000-000000000001',recording_id='20000000-0000-7000-8000-000000000004',object_key=replace(object_key,'30000000-','20000000-')",
        ),
        (
            "UPDATE memberships SET role='catalog_manager' WHERE user_id='10000000-0000-7000-8000-000000000001'",
            "UPDATE memberships SET role='owner'",
        ),
        (
            "UPDATE orgs SET closed_at=now(),purge_after=now()+interval '30 days'",
            "UPDATE orgs SET closed_at=NULL,purge_after=NULL",
        ),
        (
            "UPDATE credits SET approved_at=NULL",
            "UPDATE credits SET approved_at='2026-11-17T00:00:00Z'",
        ),
        (
            "UPDATE recordings SET duration_ms=NULL",
            "UPDATE recordings SET duration_ms=1001",
        ),
        (
            "UPDATE release_tracks SET position=2",
            "UPDATE release_tracks SET position=1",
        ),
        (
            "INSERT INTO rights_shares(id,org_id,recording_id,holder_label_id,\"right\",share) SELECT gen_random_uuid(),s.org_id,s.id,l.id,'master',100 FROM recordings s JOIN labels l USING(org_id)",
            "DELETE FROM rights_shares",
        ),
    ] {
        admin.batch_execute(change).unwrap();
        assert!(
            enqueue(&original, scoped(&mut db, ORG)).is_err(),
            "{change}"
        );
        admin.batch_execute(restore).unwrap();
    }

    // The edit commits on a different connection after review, while
    // enqueue must acquire the same release lock before it can proceed.
    let mut edit = admin.transaction().unwrap();
    edit.query_one(
        "SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))",
        &[&ORG, &RELEASE],
    )
    .unwrap();
    edit.execute(
        "UPDATE recordings SET title='Edited' WHERE org_id=$1::text::uuid",
        &[&ORG],
    )
    .unwrap();
    let (ready, wait) = std::sync::mpsc::channel();
    let competing = std::thread::spawn(move || {
        let mut db = connection();
        let tx = scoped(&mut db, ORG);
        ready.send(()).unwrap();
        enqueue(&original, tx)
    });
    wait.recv().unwrap();
    edit.commit().unwrap();
    assert!(matches!(
        competing.join().unwrap(),
        Err(StorageError::Catalogue)
    ));
    assert!(queue(ORG).claim(at(0), LEASE).unwrap().is_none());
    assert!(queue(OTHER).claim(at(0), LEASE).unwrap().is_none());

    assert!(CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).is_err());
    for (change, restore) in [
        (
            "UPDATE app.desktop_uploads SET status='rejected' WHERE format='WAV'",
            "UPDATE app.desktop_uploads SET status='ready'",
        ),
        (
            "UPDATE app.desktop_uploads SET org_id='30000000-0000-7000-8000-000000000001' WHERE format='PNG'",
            "UPDATE app.desktop_uploads SET org_id='20000000-0000-7000-8000-000000000001'",
        ),
        (
            "UPDATE app.desktop_uploads SET status='verifying' WHERE format='PNG'",
            "UPDATE app.desktop_uploads SET status='ready'",
        ),
        (
            "UPDATE app.desktop_uploads SET org_id='30000000-0000-7000-8000-000000000001' WHERE format='WAV'",
            "UPDATE app.desktop_uploads SET org_id='20000000-0000-7000-8000-000000000001'",
        ),
        (
            "UPDATE app.desktop_uploads SET owner_id=release_id WHERE format='WAV'",
            "UPDATE app.desktop_uploads SET owner_id='50000000-0000-7000-8000-000000000002' WHERE format='WAV'",
        ),
        (
            "UPDATE app.desktop_uploads SET release_id=gen_random_uuid() WHERE format='WAV'",
            "UPDATE app.desktop_uploads SET release_id='50000000-0000-7000-8000-000000000001'",
        ),
    ] {
        admin.batch_execute(change).unwrap();
        assert!(
            CatalogueDraft::select(&mut scoped(&mut db, ORG), RELEASE, &media::choices(true))
                .is_err()
        );
        admin.batch_execute(restore).unwrap();
    }
    let replaced =
        CatalogueDraft::select(&mut scoped(&mut db, ORG), RELEASE, &media::choices(true)).unwrap();
    admin
        .batch_execute("UPDATE app.desktop_uploads SET digest=repeat('a',64) WHERE format='PNG'")
        .unwrap();
    assert!(matches!(
        replaced.approve(scoped(&mut db, ORG), &facts),
        Err(StorageError::Catalogue)
    ));
    media::restore_cover(&mut admin);
    let edited =
        CatalogueDraft::select(&mut second_owner(&mut db), RELEASE, &media::choices(true)).unwrap();
    assert_eq!(edited.approve(second_owner(&mut db), &facts).unwrap(), 3);
    // Identical facts, different authority. The worker must check the new
    // approval, even after the previous owner has lost access.
    admin.batch_execute("UPDATE memberships SET role='catalog_manager' WHERE user_id='10000000-0000-7000-8000-000000000002'").unwrap();
    let replacement = CatalogueDraft::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    assert_eq!(
        replacement.approve(scoped(&mut db, ORG), &facts).unwrap(),
        4
    );
    let current = CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    // Force a change between the pre-insert read and commit. Both the job
    // and this disposable trigger's edit must roll back together.
    admin
        .batch_execute(
            "
        CREATE FUNCTION changed() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$
        BEGIN
            UPDATE public.releases SET title='Changed during insert' WHERE id=NEW.release::uuid;
            RETURN NEW;
        END $$;
        CREATE TRIGGER change_after_insert AFTER INSERT ON delivery.jobs
        FOR EACH ROW WHEN (NEW.tenant='20000000-0000-7000-8000-000000000001')
        EXECUTE FUNCTION changed()",
        )
        .unwrap();
    assert!(matches!(
        enqueue(&current, scoped(&mut db, ORG)),
        Err(StorageError::Catalogue)
    ));
    admin
        .batch_execute("DROP TRIGGER change_after_insert ON delivery.jobs")
        .unwrap();
    let mut host = test_host::TestHost {
        domain: "one.invalid",
        sessions: &mut sessions,
        worker: &mut db,
    };
    assert!(host.review(&other_cookie, RELEASE).is_err());
    assert!(host.review(&"x".repeat(43), RELEASE).is_err());
    let review = host.review(&cookie, RELEASE).unwrap();
    let (version, source, approved) = review.inputs();
    assert_eq!(version, 4);
    assert_eq!(source["release"]["id"], RELEASE);
    assert_eq!(approved, &facts);
    assert!(
        host.confirm_test_enqueue(&cookie, &review, 2, at(0))
            .is_err()
    );
    host.domain = "two.invalid";
    assert!(host.review(&other_cookie, RELEASE).is_err());
    assert!(
        host.confirm_test_enqueue(&other_cookie, &review, 4, at(0))
            .is_err()
    );
    host.domain = "one.invalid";
    // Exercise a different valid session owner and demote the reviewing
    // owner below without reinstating the revoked version 3 approver.
    admin
        .batch_execute(
            "INSERT INTO memberships(org_id,user_id,role,onboarded_at)
        SELECT org_id,'10000000-0000-7000-8000-000000000003','owner',now()
        FROM memberships WHERE user_id='10000000-0000-7000-8000-000000000001'",
        )
        .unwrap();
    for (deny, restore, _can_view_history) in [
        (
            "UPDATE label_sessions SET user_id='10000000-0000-7000-8000-000000000003'",
            "UPDATE label_sessions SET user_id='10000000-0000-7000-8000-000000000001'",
            true,
        ),
        (
            "UPDATE label_sessions SET revoked_at=now()",
            "UPDATE label_sessions SET revoked_at=NULL",
            false,
        ),
        (
            "UPDATE label_sessions SET last_used_at=now()-interval '8 days'",
            "UPDATE label_sessions SET last_used_at=now()",
            false,
        ),
        (
            "UPDATE memberships SET role='catalog_manager' WHERE user_id='10000000-0000-7000-8000-000000000001'",
            "UPDATE memberships SET role='owner' WHERE user_id='10000000-0000-7000-8000-000000000001'",
            false,
        ),
        (
            "UPDATE recordings SET title='stale' WHERE org_id='20000000-0000-7000-8000-000000000001'",
            "UPDATE recordings SET title='Edited' WHERE org_id='20000000-0000-7000-8000-000000000001'",
            true,
        ),
    ] {
        admin.batch_execute(deny).unwrap();
        #[cfg(feature = "test-host")]
        assert_eq!(
            host.test_status(&cookie, RELEASE).is_ok(),
            _can_view_history
        );
        assert!(matches!(
            host.confirm_test_enqueue(&cookie, &review, 4, at(0)),
            Err(StorageError::Catalogue)
        ));
        admin.batch_execute(restore).unwrap();
    }
    let clean = |db: &mut Client| {
        assert!(db.query_one("SELECT nullif(current_setting('app.pinned_org',true),'') IS NULL
          AND nullif(current_setting('request.jwt.claim.sub',true),'') IS NULL AND current_user::text=$1", &[&worker]).unwrap().get::<_,bool>(0));
    };
    clean(host.worker);
    #[cfg(feature = "test-host")]
    let id = owner_page::exercise(&mut host, &mut admin, &cookie, &other_cookie, &facts);
    #[cfg(not(feature = "test-host"))]
    let id = host
        .confirm_test_enqueue(&cookie, &review, version, at(0))
        .unwrap();
    clean(host.worker);
    assert!(matches!(
        host.confirm_test_enqueue(&cookie, &review, version, at(0)),
        Err(StorageError::Enqueue(EnqueueError::VersionNotNewer { .. }))
    ));
    clean(host.worker);
    let audit = admin.query_one("SELECT org_id::text,actor_id,entity_id,after->>'version' FROM audit_log WHERE action='ddex.test_enqueue' AND actor_kind='user'", &[]).unwrap();
    assert_eq!(audit.get::<_, String>(0), ORG);
    assert_eq!(
        audit.get::<_, String>(1),
        "10000000-0000-7000-8000-000000000001"
    );
    assert_eq!(audit.get::<_, String>(2), RELEASE);
    assert_eq!(audit.get::<_, String>(3), "4");
    media::exercise(id, &current, &mut db, &mut admin);
    #[cfg(feature = "test-host")]
    {
        let mut host = test_host::TestHost {
            domain: "one.invalid",
            sessions: &mut sessions,
            worker: &mut db,
        };
        owner_page::statuses(&mut host, &cookie, &other_cookie, &mut admin, facts);
        clean(host.worker);
    }
}
