//! Store deliveries: a queue in front of a distribution partner.
//!
//! The queue takes a finished DDEX ERN message and its assets, submits them
//! through a [`PartnerClient`], retries temporary failures with backoff and
//! keeps a delivery status per release and store. New releases, updates and
//! takedowns all go through it.
//!
//! It holds its state in memory: nothing survives a restart yet. It never reads
//! the clock or sleeps; callers pass `now` to [`Queue::run_due`].
//!
//! Use one queue per partner. A second distributor is another implementation of
//! [`PartnerClient`].

mod partner;
mod queue;

pub use partner::{
    Action, Asset, PartnerClient, PartnerError, PartnerRef, StoreId, StoreOutcome, StoreReport,
    Submission,
};
pub use queue::{
    Delivery, EnqueueError, Job, JobId, JobState, Queue, ReportError, RetryError, RetryPolicy,
    StoreState, StoreStatus,
};
