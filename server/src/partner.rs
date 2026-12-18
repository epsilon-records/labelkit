//! What the queue needs from a distribution partner.

/// A store as the partner names it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StoreId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewRelease,
    Update,
    Takedown,
}

/// A file that goes with the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// The name the ERN message refers to.
    pub file_name: String,
    /// Where the server reads the bytes from. The queue does not interpret it.
    pub location: String,
}

/// One message to hand to the partner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    /// The same on every attempt of one delivery. A client must use it so that
    /// a retry after a lost reply does not deliver twice.
    pub idempotency_key: String,
    pub tenant_id: String,
    pub release_id: String,
    pub version: u32,
    pub action: Action,
    pub stores: Vec<StoreId>,
    /// The DDEX ERN XML, built elsewhere.
    pub ern_xml: String,
    pub assets: Vec<Asset>,
}

/// The partner's handle for an accepted submission.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartnerRef(pub String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PartnerError {
    /// Worth trying again: network trouble, rate limit, partner outage.
    #[error("temporary partner error: {0}")]
    Temporary(String),
    /// The partner refused the message; sending it again cannot help.
    #[error("partner rejected the message: {0}")]
    Rejected(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreOutcome {
    Processing,
    Live,
    TakenDown,
    Rejected(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreReport {
    pub store: StoreId,
    pub outcome: StoreOutcome,
}

/// A distributor. Calls block.
pub trait PartnerClient {
    /// Uploads the assets and submits the message.
    fn submit(&self, submission: &Submission) -> Result<PartnerRef, PartnerError>;

    /// Where an accepted submission stands in each store. A partner that only
    /// sends webhooks can return an empty list and feed [`crate::Queue::apply_report`].
    fn status(
        &self,
        tenant_id: &str,
        reference: &PartnerRef,
    ) -> Result<Vec<StoreReport>, PartnerError>;
}
