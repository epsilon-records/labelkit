use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const MASTER: &str = "40000000-0000-7000-8000-000000000001";
const COVER: &str = "40000000-0000-7000-8000-000000000002";
const RECORDING: &str = "20000000-0000-7000-8000-000000000004";
const LOCAL_RELEASE: &str = "50000000-0000-7000-8000-000000000001";
const LOCAL_OWNER: &str = "50000000-0000-7000-8000-000000000002";
const UPLOAD: &str = "50000000-0000-7000-8000-000000000003";

pub(super) fn choices(desktop: bool) -> MediaSelection {
    let master = if desktop {
        MasterSelection::Desktop {
            id: UPLOAD.into(),
            owner: LOCAL_OWNER.into(),
        }
    } else {
        MasterSelection::Web { id: MASTER.into() }
    };
    MediaSelection {
        desktop_release: LOCAL_RELEASE.into(),
        cover: COVER.into(),
        masters: BTreeMap::from([(RECORDING.into(), master)]),
    }
}

const WAV: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 96, 96, 96, 0, 0, 0, 4, 0,
    1, 246, 23, 56, 85, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

pub(super) fn seed(admin: &mut Client) {
    admin.execute("INSERT INTO masters(id,org_id,recording_id,object_key,size_bytes,sha256,claimed_sha256,file_name,status,completed_at,uploaded_by)
        SELECT $1::text::uuid,org_id,id,'orgs/'||org_id||'/recordings/'||id||'/masters/'||$1||'.wav',
        octet_length($2::bytea),encode(sha256($2),'hex'),encode(sha256($2),'hex'),'unused','ready',now(),'fixture'
        FROM recordings WHERE id=$3::text::uuid", &[&MASTER,&WAV,&RECORDING]).unwrap();
    for (id, owner, format, bytes) in [
        (COVER, LOCAL_RELEASE, "PNG", PNG),
        (UPLOAD, LOCAL_OWNER, "WAV", WAV),
    ] {
        admin.execute("INSERT INTO app.desktop_uploads(org_id,id,actor,release_id,owner_id,format,bytes,digest,upload_id,status)
            VALUES ($1::text::uuid,$2::text::uuid,gen_random_uuid(),$3::text::uuid,$4::text::uuid,$5,
                octet_length($6::bytea),encode(sha256($6),'hex'),'unused','ready')",
            &[&ORG,&id,&LOCAL_RELEASE,&owner,&format,&bytes]).unwrap();
    }
}

pub(super) fn restore_cover(admin: &mut Client) {
    admin.execute("UPDATE app.desktop_uploads SET digest=encode(sha256($1::bytea),'hex') WHERE format='PNG'", &[&PNG]).unwrap();
}

type Staged = BTreeMap<(String, String), Arc<[u8]>>;
#[derive(Default)]
struct Fake {
    partner: FakePartner,
    staged: RefCell<Staged>,
    fault: Cell<Option<Fault>>,
}

#[derive(Clone, Copy)]
enum Fault {
    Missing,
    Truncated,
    Corrupt,
    Replace,
    Temporary,
}

#[cfg(feature = "test-host")]
pub(super) fn accepting(action: Action) -> impl TestStorage {
    let mut fake = Fake::default();
    fake.partner.fixed_reference = Some(PartnerRef(format!("simulated-{action:?}")));
    fake
}

impl TestStorage for Fake {
    fn read(&self, key: &str) -> Result<Arc<[u8]>, TransferError> {
        if key == format!("orgs/{ORG}/desktop/{LOCAL_RELEASE}/{LOCAL_OWNER}/{UPLOAD}.wav") {
            return Ok(WAV.into());
        }
        assert_eq!(
            key,
            format!("orgs/{ORG}/desktop/{LOCAL_RELEASE}/{LOCAL_RELEASE}/{COVER}.png")
        );
        match self.fault.get() {
            Some(Fault::Missing) => Err(TransferError::Invalid),
            Some(Fault::Truncated) => Ok(PNG[1..].into()),
            Some(Fault::Corrupt) => {
                let mut changed = PNG.to_vec();
                changed[16] ^= 1;
                Ok(changed.into())
            }
            _ => Ok(PNG.into()),
        }
    }

    fn stage(&self, job: &str, file: &str, bytes: Arc<[u8]>) -> Result<(), TransferError> {
        if file.ends_with(".png") {
            match self.fault.get() {
                Some(Fault::Temporary) => return Err(TransferError::Temporary),
                Some(Fault::Replace) => {
                    database().0.connect(NoTls).unwrap().batch_execute(
                        "UPDATE app.desktop_uploads SET id=gen_random_uuid() WHERE format='PNG'").unwrap();
                }
                _ => {}
            }
        }
        if let Some(old) = self
            .staged
            .borrow_mut()
            .insert((job.into(), file.into()), bytes.clone())
        {
            assert_eq!(old, bytes);
        }
        Ok(())
    }
}

impl PartnerClient for Fake {
    fn submit(&self, job: &Submission) -> Result<PartnerRef, PartnerError> {
        assert_eq!(job.assets.len(), 2);
        for (asset, expected) in job.assets.iter().zip([WAV, PNG]) {
            assert_eq!(
                &*self.staged.borrow()[&(job.idempotency_key.clone(), asset.file_name.clone())],
                expected
            );
        }
        self.partner.submit(job)
    }
    fn status(&self, _: &str, _: &PartnerRef) -> Result<Vec<StoreReport>, PartnerError> {
        unreachable!()
    }
}

pub(super) fn exercise(
    mut id: JobId,
    current: &CatalogueRelease,
    db: &mut Client,
    admin: &mut Client,
) {
    let mut q = queue(ORG);
    let fake = Fake::default();
    let claim = q.claim(at(0), LEASE).unwrap().unwrap();
    assert!(matches!(
        q.submit(claim, &fake.partner, at(0)),
        Err(StorageError::Catalogue)
    ));
    let claim = q.claim(at(10), LEASE).unwrap().unwrap();
    let clock = || {
        if fake.staged.borrow().is_empty() {
            at(10)
        } else {
            at(20)
        }
    };
    assert!(matches!(
        q.submit_test_media(claim, &fake, clock),
        Err(StorageError::Stale)
    ));
    assert!(fake.partner.sent.borrow().is_empty());
    assert_eq!(q.job(id).unwrap().attempts, 0);
    for fault in [
        Fault::Missing,
        Fault::Truncated,
        Fault::Corrupt,
        Fault::Replace,
    ] {
        fake.fault.set(Some(fault));
        let claim = q.claim(at(20), LEASE).unwrap().unwrap();
        assert_eq!(q.submit_test_media(claim, &fake, || at(20)).unwrap(), id);
        assert!(matches!(q.job(id).unwrap().state, JobState::Rejected(_)));
        assert!(fake.partner.sent.borrow().is_empty());
        if matches!(fault, Fault::Replace) {
            assert!(enqueue(current, scoped(db, ORG)).is_err());
            admin
                .execute(
                    "UPDATE app.desktop_uploads SET id=$1::text::uuid WHERE format='PNG'",
                    &[&COVER],
                )
                .unwrap();
        }
        id = enqueue(current, scoped(db, ORG)).unwrap();
    }
    fake.fault.set(Some(Fault::Temporary));
    let claim = q.claim(at(20), LEASE).unwrap().unwrap();
    q.submit_test_media(claim, &fake, || at(20)).unwrap();
    assert!(fake.partner.sent.borrow().is_empty());
    assert!(q.claim(at(79), LEASE).unwrap().is_none());
    fake.fault.set(None);
    fake.partner
        .fail_next(PartnerError::Temporary("sensitive diagnostic".into()));
    let claim = q.claim(at(80), LEASE).unwrap().unwrap();
    assert_eq!(q.submit_test_media(claim, &fake, || at(80)).unwrap(), id);
    let stalled = q.job(id).unwrap();
    assert!(matches!(&stalled.state,JobState::Stalled(reason) if reason=="temporary test failure"));
    let payload = serde_json::to_string(&stalled).unwrap();
    assert!(!payload.contains("sensitive") && !payload.contains("orgs/"));
    q.retry(id, at(81)).unwrap();
    fake.partner
        .fail_next(PartnerError::Unknown("reply lost".into()));
    let claim = q.claim(at(81), LEASE).unwrap().unwrap();
    q.submit_test_media(claim, &fake, || at(81)).unwrap();
    assert!(matches!(
        q.job(id).unwrap().state,
        JobState::Unconfirmed { .. }
    ));
    let sent = fake.partner.sent.borrow();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
    assert_eq!(sent[0].tenant_id, ORG);
    assert_eq!(sent[0].version, 4);
    assert!(sent[0].ern_xml.contains("Edited"));
    assert!(q.retry(id, at(9999)).is_err());
    assert!(q.claim(at(9999), LEASE).unwrap().is_none());
    assert!(enqueue(current, scoped(db, ORG)).is_err());
}
