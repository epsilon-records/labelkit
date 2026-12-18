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
    admin
        .batch_execute(include_str!("../fixtures/catalogue.sql"))
        .unwrap();
    admin
        .batch_execute(&format!("GRANT labelkit_app TO {worker}"))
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
    let mut db = connection();
    assert!(CatalogueRelease::load(&mut db.transaction().unwrap(), RELEASE).is_err());
    assert!(CatalogueRelease::load(&mut scoped(&mut db, OTHER), RELEASE).is_err());
    let original = CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    assert!(enqueue(&original, scoped(&mut db, OTHER)).is_err());
    admin
        .batch_execute(
            "DELETE FROM memberships WHERE org_id='20000000-0000-7000-8000-000000000001'",
        )
        .unwrap();
    assert!(matches!(
        enqueue(&original, scoped(&mut db, ORG)),
        Err(StorageError::Catalogue)
    ));
    admin.batch_execute("INSERT INTO memberships SELECT '20000000-0000-7000-8000-000000000001',user_id,role,onboarded_at FROM memberships").unwrap();

    for (change, restore) in [
        (
            "UPDATE memberships SET role='catalog_manager'",
            "UPDATE memberships SET role='owner'",
        ),
        (
            "UPDATE orgs SET closed_at=now()",
            "UPDATE orgs SET closed_at=NULL",
        ),
        (
            "UPDATE releases SET delivery_version=8",
            "UPDATE releases SET delivery_version=7",
        ),
        (
            "UPDATE releases SET delivery_version=NULL",
            "UPDATE releases SET delivery_version=7",
        ),
        (
            "UPDATE credits SET approved_at=NULL",
            "UPDATE credits SET approved_at='2026-11-17T00:00:00Z'",
        ),
        (
            "UPDATE recordings SET parental_warning=NULL",
            "UPDATE recordings SET parental_warning='NotExplicit'",
        ),
        (
            "UPDATE release_tracks SET recording_id=release_id",
            "UPDATE release_tracks SET recording_id=(SELECT id FROM recordings WHERE org_id=release_tracks.org_id)",
        ),
        (
            "INSERT INTO rights_shares SELECT org_id,id,NULL FROM recordings",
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

    let current = CatalogueRelease::load(&mut scoped(&mut db, ORG), RELEASE).unwrap();
    // Force a change between the pre-insert read and commit. Both the job
    // and this disposable trigger's edit must roll back together.
    admin
        .batch_execute(
            "
        CREATE FUNCTION changed() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$
        BEGIN
            UPDATE public.releases SET delivery_version=8 WHERE id=NEW.release::uuid;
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
    let id = enqueue(&current, scoped(&mut db, ORG)).unwrap();
    assert!(matches!(
        enqueue(&current, scoped(&mut db, ORG)),
        Err(StorageError::Enqueue(EnqueueError::VersionNotNewer { .. }))
    ));
    let partner = FakePartner::default();
    partner.fail_next(PartnerError::Unknown("reply lost".into()));
    assert_eq!(send(&mut queue(ORG), &partner, 0), id);
    let sent = partner.sent.borrow();
    assert_eq!(sent[0].tenant_id, ORG);
    assert_eq!(sent[0].version, 7);
    assert!(sent[0].ern_xml.contains("Edited"));
    assert!(queue(ORG).retry(id, at(9999)).is_err());
    assert!(queue(ORG).claim(at(9999), LEASE).unwrap().is_none());
    assert!(enqueue(&current, scoped(&mut db, ORG)).is_err());
}
