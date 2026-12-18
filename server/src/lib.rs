//! Store deliveries: a queue in front of a distribution partner.
//!
//! The queue takes a finished DDEX ERN message and its assets, submits them
//! through a [`PartnerClient`], retries temporary failures with backoff and
//! keeps a delivery status per release and store. New releases, updates and
//! takedowns all go through it.
//!
//! [`DurableQueue`] persists to PostgreSQL. [`Queue`] is in-memory only. Pass
//! timestamps explicitly to both.
//!
//! Supply canonical tenant IDs from authenticated server context, including
//! for webhooks. Only trusted workers should access the partner and run or
//! poll the whole queue. Partner references must be unique within a tenant.
//!
//! Use one queue per partner. A second distributor is another implementation of
//! [`PartnerClient`].

mod catalogue;
pub use catalogue::{
    CatalogueDraft, CatalogueRelease, DeliveryFacts, MasterSelection, MediaSelection,
    RecordingFacts,
};
mod durable;
pub mod ern;
pub use durable::{Claim, DurableQueue, Resolution, StorageError};
mod media;
pub use media::{TestStorage, TransferError};
mod partner;
mod queue;

#[cfg(feature = "test-host")]
pub mod test_host;

pub use partner::{
    Action, Asset, PartnerClient, PartnerError, PartnerRef, StoreId, StoreOutcome, StoreReport,
    Submission,
};
pub use queue::{
    Delivery, EnqueueError, Job, JobId, JobState, Queue, ReportError, RetryError, RetryPolicy,
    StoreState, StoreStatus,
};
