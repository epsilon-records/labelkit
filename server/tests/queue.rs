mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use labelkit_server::*;
use support::FakePartner;

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn queue() -> Queue<FakePartner> {
    Queue::new(
        FakePartner::default(),
        RetryPolicy {
            max_attempts: 3,
            first_delay: Duration::from_secs(10),
            max_delay: Duration::from_secs(100),
        },
    )
}

fn store(name: &str) -> StoreId {
    StoreId(name.into())
}

fn delivery(version: u32, action: Action) -> Delivery {
    Delivery {
        release_id: "release-1".into(),
        version,
        action,
        stores: vec![store("a"), store("b")],
        ern_xml: "<NewReleaseMessage/>".into(),
        assets: vec![Asset {
            file_name: "01.wav".into(),
            location: "masters/01.wav".into(),
        }],
    }
}

fn temporary() -> PartnerError {
    PartnerError::Temporary("timeout".into())
}

fn state(queue: &Queue<FakePartner>, name: &str) -> StoreState {
    queue.release_status("release-1")[&store(name)]
        .state
        .clone()
}

#[test]
fn retries_with_growing_delays_and_one_key() {
    let mut q = queue();
    q.partner().fail_next(temporary());
    q.partner().fail_next(temporary());
    let id = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();

    assert_eq!(q.run_due(at(0)), [id]);
    assert!(q.run_due(at(9)).is_empty());
    assert_eq!(q.run_due(at(10)), [id]);
    assert!(q.run_due(at(29)).is_empty());
    assert_eq!(q.run_due(at(30)), [id]);
    assert!(matches!(q.job(id).unwrap().state, JobState::Accepted(_)));
    assert!(q.run_due(at(1000)).is_empty());

    let sent = q.partner().sent.borrow();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|s| *s == sent[0]));
}

#[test]
fn delay_is_capped() {
    let policy = RetryPolicy::default();
    assert_eq!(policy.delay(1), policy.first_delay);
    assert_eq!(policy.delay(2), policy.first_delay * 2);
    assert_eq!(policy.delay(u32::MAX), policy.max_delay);
}

#[test]
fn refuses_a_second_delivery_of_a_version() {
    let mut q = queue();
    q.enqueue(delivery(2, Action::NewRelease), at(0)).unwrap();
    let refused = |version| EnqueueError::VersionNotNewer { version, latest: 2 };

    for _ in 0..2 {
        assert_eq!(
            q.enqueue(delivery(2, Action::NewRelease), at(0)),
            Err(refused(2))
        );
        assert_eq!(
            q.enqueue(delivery(2, Action::Update), at(0)),
            Err(refused(2))
        );
        assert_eq!(
            q.enqueue(delivery(1, Action::Update), at(0)),
            Err(refused(1))
        );
        // Still refused once it has been sent.
        q.run_due(at(0));
    }
    assert_eq!(
        q.enqueue(delivery(3, Action::NewRelease), at(0)),
        Err(EnqueueError::AlreadyDelivered)
    );
    assert_eq!(q.partner().sent.borrow().len(), 1);
}

#[test]
fn a_rejection_is_not_retried_and_frees_the_version() {
    let mut q = queue();
    q.partner()
        .fail_next(PartnerError::Rejected("bad UPC".into()));
    let id = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    q.run_due(at(0));

    assert_eq!(state(&q, "a"), StoreState::Rejected("bad UPC".into()));
    assert!(q.run_due(at(1000)).is_empty());
    assert_eq!(q.retry(id, at(1000)), Err(RetryError::NotStalled));

    q.enqueue(delivery(1, Action::NewRelease), at(1000))
        .unwrap();
    q.run_due(at(1000));
    let sent = q.partner().sent.borrow();
    assert_ne!(sent[0].idempotency_key, sent[1].idempotency_key);
}

#[test]
fn a_stalled_delivery_keeps_its_version_and_can_be_retried() {
    let mut q = queue();
    for _ in 0..3 {
        q.partner().fail_next(temporary());
    }
    let id = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    for t in [0, 10, 30] {
        q.run_due(at(t));
    }
    assert_eq!(state(&q, "a"), StoreState::Stalled("timeout".into()));
    assert!(q.enqueue(delivery(1, Action::NewRelease), at(40)).is_err());

    q.retry(id, at(40)).unwrap();
    assert_eq!(q.run_due(at(40)), [id]);
    assert_eq!(state(&q, "a"), StoreState::Submitted);
    let sent = q.partner().sent.borrow();
    assert_eq!(sent[0].idempotency_key, sent[3].idempotency_key);
}

#[test]
fn a_stalled_delivery_cannot_overtake_a_takedown() {
    let mut q = queue();
    for _ in 0..3 {
        q.partner().fail_next(temporary());
    }
    let id = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    for t in [0, 10, 30] {
        q.run_due(at(t));
    }
    let takedown = q.enqueue(delivery(1, Action::Takedown), at(40)).unwrap();

    assert_eq!(q.retry(id, at(40)), Err(RetryError::Superseded));
    assert_eq!(q.run_due(at(40)), [takedown]);
}

#[test]
fn a_takedown_waits_for_the_delivery_before_it() {
    let mut q = queue();
    q.partner().fail_next(temporary());
    let first = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    let takedown = q.enqueue(delivery(1, Action::Takedown), at(0)).unwrap();
    let mut other = delivery(1, Action::NewRelease);
    other.release_id = "release-2".into();
    let other = q.enqueue(other, at(0)).unwrap();

    assert_eq!(q.run_due(at(0)), [first, other]);
    assert!(q.run_due(at(9)).is_empty());
    assert_eq!(q.run_due(at(10)), [first, takedown]);
}

#[test]
fn updates_and_takedowns_need_a_delivery_first() {
    let mut q = queue();
    for action in [Action::Update, Action::Takedown] {
        assert_eq!(
            q.enqueue(delivery(1, action), at(0)),
            Err(EnqueueError::NothingDelivered)
        );
    }
    q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    q.enqueue(delivery(2, Action::Update), at(0)).unwrap();
    assert!(q.enqueue(delivery(1, Action::Takedown), at(0)).is_err());
    q.enqueue(delivery(2, Action::Takedown), at(0)).unwrap();
    assert_eq!(
        q.enqueue(delivery(2, Action::Takedown), at(0)),
        Err(EnqueueError::AlreadyTakenDown)
    );
    // A newer version can bring a taken-down release back.
    q.enqueue(delivery(3, Action::NewRelease), at(0)).unwrap();
}

#[test]
fn stores_can_be_taken_down_one_at_a_time() {
    let mut q = queue();
    q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    let from = |name: &str| {
        let mut takedown = delivery(1, Action::Takedown);
        takedown.stores = vec![store(name)];
        takedown
    };
    q.enqueue(from("a"), at(0)).unwrap();
    assert_eq!(
        q.enqueue(from("a"), at(0)),
        Err(EnqueueError::AlreadyTakenDown)
    );
    q.enqueue(from("b"), at(0)).unwrap();
}

#[test]
fn refuses_an_incomplete_delivery() {
    let mut q = queue();
    let mut no_stores = delivery(1, Action::NewRelease);
    no_stores.stores.clear();
    let mut no_ern = delivery(1, Action::NewRelease);
    no_ern.ern_xml.clear();
    for incomplete in [no_stores, no_ern] {
        assert_eq!(q.enqueue(incomplete, at(0)), Err(EnqueueError::Incomplete));
    }
}

#[test]
fn keeps_a_status_per_store_from_polls_and_webhooks() {
    let mut q = queue();
    let id = q.enqueue(delivery(1, Action::NewRelease), at(0)).unwrap();
    assert_eq!(state(&q, "a"), StoreState::Queued);
    q.run_due(at(0));
    let reference = q.job(id).unwrap().submission().idempotency_key.clone();

    q.partner().answer(&reference, Err(temporary()));
    assert_eq!(q.poll(), [(id, temporary())]);
    assert_eq!(state(&q, "a"), StoreState::Submitted);

    let live = |name: &str| StoreReport {
        store: store(name),
        outcome: StoreOutcome::Live,
    };
    q.partner()
        .answer(&reference, Ok(vec![live("a"), live("unknown")]));
    assert!(q.poll().is_empty());
    assert_eq!(state(&q, "a"), StoreState::Live);
    assert_eq!(state(&q, "b"), StoreState::Submitted);
    assert_eq!(q.release_status("release-1").len(), 2);

    let rejected = StoreReport {
        store: store("b"),
        outcome: StoreOutcome::Rejected("artwork".into()),
    };
    let reference = PartnerRef(reference);
    q.apply_report(&reference, &[rejected]).unwrap();
    assert_eq!(state(&q, "b"), StoreState::Rejected("artwork".into()));
    assert_eq!(
        q.apply_report(&PartnerRef("nope".into()), &[]),
        Err(ReportError::UnknownReference)
    );

    let mut takedown = delivery(1, Action::Takedown);
    takedown.stores = vec![store("a")];
    q.enqueue(takedown, at(1)).unwrap();
    assert_eq!(state(&q, "a"), StoreState::Queued);
    assert_eq!(state(&q, "b"), StoreState::Rejected("artwork".into()));
}
