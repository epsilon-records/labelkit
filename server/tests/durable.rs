//! Run with QUEUE_TEST_URL pointing at a disposable local PostgreSQL cluster.
//! Creates a fresh database and non-login role. Never uses DATABASE_URL.
#[path = "support/catalogue.rs"]
mod catalogue;
mod support;
// Keep the default durable suite intact. With test-host enabled CI uses
// the server crate's adapter directly via the import below.
#[cfg(not(feature = "test-host"))]
#[path = "../src/test_host.rs"]
mod test_host;

use labelkit_server::*;
use postgres::{Client, Config, NoTls, config::Host};
use std::sync::{Arc, Barrier, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::FakePartner;

fn database() -> (&'static Config, &'static str) {
    static CONFIG: OnceLock<(Config, String)> = OnceLock::new();
    let (config, name) = CONFIG.get_or_init(|| {
        let mut config: Config = std::env::var("QUEUE_TEST_URL").unwrap().parse().unwrap();
        assert!(
            matches!(config.get_hosts(), [Host::Tcp(h)] if h == "127.0.0.1" || h == "localhost")
                || matches!(config.get_hosts(), [Host::Unix(_)])
        );
        assert!(config.get_hostaddrs().is_empty());
        let name = format!("queue_test_{}", std::process::id());
        let mut admin = config.connect(NoTls).unwrap();
        admin
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .unwrap();
        config.dbname(&name);
        let mut db = config.connect(NoTls).unwrap();
        db.batch_execute(include_str!("../schema.sql")).unwrap();
        db.batch_execute(&format!(
            "CREATE ROLE {name} NOLOGIN;
            GRANT {name} TO CURRENT_USER;
            GRANT USAGE ON SCHEMA delivery TO {name};
            GRANT USAGE ON SEQUENCE delivery.ids TO {name};
            GRANT SELECT, INSERT, UPDATE ON delivery.jobs TO {name}"
        ))
        .unwrap();
        (config, name)
    });
    (config, name)
}

fn connection() -> Client {
    let (config, name) = database();
    let mut db = config.connect(NoTls).unwrap();
    db.batch_execute(&format!("SET ROLE {name}")).unwrap();
    db
}

fn queue(tenant: &str) -> DurableQueue {
    DurableQueue::new(
        connection(),
        tenant.into(),
        RetryPolicy {
            max_attempts: 2,
            ..Default::default()
        },
    )
}

fn delivery(tenant: &str) -> Delivery {
    Delivery {
        tenant_id: tenant.into(),
        release_id: "release".into(),
        version: 1,
        action: Action::NewRelease,
        stores: vec![StoreId("a".into()), StoreId("b".into())],
        ern_xml: "<NewReleaseMessage/>".into(),
        assets: vec![],
    }
}

fn at(s: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(s)
}
const LEASE: Duration = Duration::from_secs(10);

fn send(q: &mut DurableQueue, p: &impl PartnerClient, s: u64) -> JobId {
    let claim = q.claim(at(s), LEASE).unwrap().unwrap();
    q.submit(claim, p, at(s)).unwrap()
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn competing_connections_and_reclaim_before_submit() {
    let gate = Arc::new(Barrier::new(2));
    let workers = [0, 1].map(|_| {
        let gate = gate.clone();
        std::thread::spawn(move || {
            let mut q = queue("race");
            gate.wait();
            let enqueue = q.enqueue(delivery("race"), at(0));
            gate.wait();
            (enqueue, q.claim(at(0), LEASE).unwrap())
        })
    });
    let results = workers.map(|w| w.join().unwrap());
    assert_eq!(results.iter().filter(|(r, _)| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|(r, _)| matches!(
                r,
                Err(StorageError::Enqueue(EnqueueError::VersionNotNewer { .. }))
            ))
            .count(),
        1
    );
    let mut claims = results.into_iter().filter_map(|(_, c)| c);
    let stale = claims.next().unwrap();
    assert!(claims.next().is_none());
    let p = FakePartner::default();
    assert!(queue("race").claim(at(9), LEASE).unwrap().is_none());
    let current = queue("race").claim(at(10), LEASE).unwrap().unwrap();
    assert!(matches!(
        queue("race").submit(stale, &p, at(1)),
        Err(StorageError::Stale)
    ));
    queue("race").submit(current, &p, at(11)).unwrap();
    assert_eq!(p.sent.borrow().len(), 1);
    assert!(queue("race").enqueue(delivery("race"), at(100)).is_err());
}

struct InterruptedPartner {
    gate: Arc<Barrier>,
}
impl PartnerClient for InterruptedPartner {
    fn submit(&self, _: &Submission) -> Result<PartnerRef, PartnerError> {
        self.gate.wait();
        self.gate.wait();
        Err(PartnerError::Temporary("late".into()))
    }
    fn status(&self, _: &str, _: &PartnerRef) -> Result<Vec<StoreReport>, PartnerError> {
        unreachable!()
    }
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn no_replay_or_late_overwrite_after_submit() {
    let id = queue("flight").enqueue(delivery("flight"), at(0)).unwrap();
    let mut later = delivery("flight");
    later.action = Action::Update;
    later.version = 2;
    queue("flight").enqueue(later, at(0)).unwrap();
    let gate = Arc::new(Barrier::new(2));
    let partner = InterruptedPartner { gate: gate.clone() };
    let worker = std::thread::spawn(move || {
        let mut q = queue("flight");
        let claim = q.claim(at(0), LEASE).unwrap().unwrap();
        q.submit(claim, &partner, at(0))
    });
    gate.wait();
    let mut q = queue("flight");
    assert!(q.claim(at(999), LEASE).unwrap().is_none());
    assert!(q.retry(id, at(999)).is_err());
    let pending = q.unconfirmed().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, id);
    assert!(queue("unrelated").unconfirmed().unwrap().is_empty());
    let JobState::Unconfirmed { token } = pending[0].state else {
        panic!()
    };
    q.reconcile(
        id,
        token,
        Resolution::Accepted(PartnerRef("confirmed".into())),
    )
    .unwrap();
    gate.wait();
    assert!(matches!(worker.join().unwrap(), Err(StorageError::Stale)));
    assert!(matches!(
        queue("flight").job(id).unwrap().state,
        JobState::Accepted(_)
    ));
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn retries_and_unknown_outcomes_survive_reopening() {
    let id = queue("backoff")
        .enqueue(delivery("backoff"), at(0))
        .unwrap();
    let p = FakePartner::default();
    for s in [0, 60] {
        p.fail_next(PartnerError::Temporary("rate limited".into()));
        assert_eq!(send(&mut queue("backoff"), &p, s), id);
        assert!(queue("backoff").claim(at(s + 59), LEASE).unwrap().is_none());
    }
    let job = queue("backoff").job(id).unwrap();
    assert_eq!(job.attempts, 2);
    assert!(matches!(job.state, JobState::Stalled(_)));
    queue("backoff").retry(id, at(120)).unwrap();
    p.fail_next(PartnerError::Unknown("lost reply".into()));
    send(&mut queue("backoff"), &p, 120);
    assert_eq!(p.sent.borrow()[0], p.sent.borrow()[2]);
    assert!(queue("backoff").claim(at(9999), LEASE).unwrap().is_none());
    assert!(queue("backoff").retry(id, at(9999)).is_err());
    assert!(
        queue("backoff")
            .enqueue(delivery("backoff"), at(9999))
            .is_err()
    );
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn terminal_reports_and_references_are_tenant_local() {
    let mut p = FakePartner::default();
    let reference = PartnerRef("same".into());
    p.fixed_reference = Some(reference.clone());
    let report = |outcome| StoreReport {
        store: StoreId("a".into()),
        outcome,
    };
    let first = queue("one").enqueue(delivery("one"), at(0)).unwrap();
    send(&mut queue("one"), &p, 0);
    assert!(queue("two").job(first).is_err());
    assert!(queue("two").apply_report(&reference, &[]).is_err());
    assert!(queue("two").enqueue(delivery("one"), at(0)).is_err());
    queue("two").enqueue(delivery("two"), at(0)).unwrap();
    send(&mut queue("two"), &p, 0);
    queue("one")
        .apply_report(&reference, &[report(StoreOutcome::Live)])
        .unwrap();
    p.answer(
        "one",
        "same",
        Ok(vec![
            report(StoreOutcome::TakenDown),
            StoreReport {
                store: StoreId("b".into()),
                outcome: StoreOutcome::Rejected("invalid".into()),
            },
        ]),
    );
    queue("one").poll(&p).unwrap();
    let status = queue("one").release_status("release").unwrap();
    assert_eq!(status[&StoreId("a".into())].state, StoreState::Live);
    assert_eq!(
        status[&StoreId("b".into())].state,
        StoreState::Rejected("invalid".into())
    );
    assert_eq!(
        queue("two").release_status("release").unwrap()[&StoreId("a".into())].state,
        StoreState::Submitted
    );
    assert!(
        connection()
            .query("SELECT * FROM delivery.jobs", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn failed_acceptance_commit_never_replays_or_aliases_a_reference() {
    let mut p = FakePartner::default();
    p.fixed_reference = Some(PartnerRef("duplicate".into()));
    let mut q = queue("commit");
    let first = q.enqueue(delivery("commit"), at(0)).unwrap();
    send(&mut q, &p, 0);
    let mut second = delivery("commit");
    second.release_id = "another".into();
    let id = q.enqueue(second, at(1)).unwrap();
    let claim = q.claim(at(1), LEASE).unwrap().unwrap();
    assert!(matches!(
        q.submit(claim, &p, at(1)),
        Err(StorageError::Database(_))
    ));
    drop(q);

    let mut reopened = queue("commit");
    assert!(reopened.claim(at(1000), LEASE).unwrap().is_none());
    assert!(matches!(
        reopened.job(first).unwrap().state,
        JobState::Accepted(_)
    ));
    assert!(matches!(
        reopened.job(id).unwrap().state,
        JobState::Unconfirmed { .. }
    ));
    assert_eq!(p.sent.borrow().len(), 2);
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn rejection_frees_version_and_invalidates_pending_takedown() {
    let p = FakePartner::default();
    let mut q = queue("reject");
    let first = q.enqueue(delivery("reject"), at(0)).unwrap();
    let mut remove = delivery("reject");
    remove.action = Action::Takedown;
    let second = q.enqueue(remove, at(0)).unwrap();
    p.fail_next(PartnerError::Rejected("invalid".into()));
    send(&mut q, &p, 0);
    drop(q);

    assert!(queue("reject").claim(at(1), LEASE).unwrap().is_none());
    let mut reopened = queue("reject");
    for id in [first, second] {
        assert!(matches!(
            reopened.job(id).unwrap().state,
            JobState::Rejected(_)
        ));
    }
    let replacement = reopened.enqueue(delivery("reject"), at(1)).unwrap();
    assert_ne!(replacement, first);
    assert_eq!(p.sent.borrow().len(), 1);
}

#[test]
#[ignore = "requires disposable local PostgreSQL"]
fn generated_release_survives_restart_and_ambiguous_submission() {
    let tenant = "00000000-0000-7000-8000-000000000001";
    let mut source: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/release.json")).unwrap();
    let snapshot: ern::Snapshot = serde_json::from_value(source.clone()).unwrap();
    let header = ern::Header {
        sender_dpid: "PADPIDATESTONLY",
        recipient_dpid: "PADPIDATESTRECIPIENT",
        message_id: "queue-fixture",
        created: time::macros::datetime!(2026-11-17 12:00 UTC),
    };
    let enqueue = |q: &mut DurableQueue, s: &ern::Snapshot, version| {
        q.enqueue_test_release(s, &header, version, vec![StoreId("fake".into())], at(0))
    };
    let mut other = queue("wrong-tenant");
    assert!(matches!(
        enqueue(&mut other, &snapshot, 1),
        Err(StorageError::Metadata(_))
    ));
    assert!(other.claim(at(0), LEASE).unwrap().is_none());

    let mut q = queue(tenant);
    source["release"]["genre"] = serde_json::json!("");
    assert!(matches!(
        enqueue(&mut q, &serde_json::from_value(source.clone()).unwrap(), 1),
        Err(StorageError::Metadata(_))
    ));
    assert!(q.claim(at(0), LEASE).unwrap().is_none());
    let id = enqueue(&mut q, &snapshot, 1).unwrap();
    drop(q);
    source["release"]["genre"] = serde_json::json!("Changed");
    let changed = serde_json::from_value(source).unwrap();
    assert!(matches!(
        enqueue(&mut queue(tenant), &changed, 1),
        Err(StorageError::Enqueue(_))
    ));
    let partner = FakePartner::default();
    partner.fail_next(PartnerError::Temporary("rate limited".into()));
    assert_eq!(send(&mut queue(tenant), &partner, 0), id);
    partner.fail_next(PartnerError::Unknown("reply lost".into()));
    assert_eq!(send(&mut queue(tenant), &partner, 60), id);
    let sent = partner.sent.borrow();
    assert_eq!(sent[0], sent[1]);
    assert_eq!(sent[0].tenant_id, tenant);
    assert_eq!(sent[0].version, 1);
    assert_eq!(sent[0].ern_xml, snapshot.generate(tenant, &header).unwrap());
    assert_eq!(sent[0].release_id, "00000000-0000-7000-8000-000000000003");
    let mut q = queue(tenant);
    assert!(q.claim(at(9999), LEASE).unwrap().is_none());
    assert!(q.retry(id, at(9999)).is_err());
    assert!(enqueue(&mut q, &changed, 2).is_err());
}
