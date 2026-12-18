//! The delivery queue.
//!
//! Rules:
//! - A release version is delivered once. New releases and updates need a
//!   version higher than any already queued or sent.
//! - A release the partner rejected frees its version: nothing was delivered.
//! - A delivery that ran out of attempts keeps its version for manual retry.
//!   [`Queue::retry`] sends the same submission again.
//! - Jobs for one release are sent in the order they were queued.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use crate::partner::{
    Action, Asset, PartnerClient, PartnerError, PartnerRef, StoreId, StoreOutcome, StoreReport,
    Submission,
};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobId(pub(crate) i64);

/// What the caller asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub tenant_id: String,
    pub release_id: String,
    pub version: u32,
    pub action: Action,
    pub stores: Vec<StoreId>,
    pub ern_xml: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Submissions per delivery, the first one included.
    pub max_attempts: u32,
    /// Wait after the first failure; it doubles after each later one.
    pub first_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 8,
            first_delay: Duration::from_secs(60),
            max_delay: Duration::from_secs(6 * 60 * 60),
        }
    }
}

impl RetryPolicy {
    /// The wait after `attempts` failed submissions.
    pub fn delay(&self, attempts: u32) -> Duration {
        let factor = 2u32.saturating_pow(attempts.saturating_sub(1));
        self.first_delay.saturating_mul(factor).min(self.max_delay)
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Waiting to be sent, from `not_before` on.
    Queued {
        not_before: SystemTime,
        last_error: Option<String>,
    },
    Accepted(PartnerRef),
    Rejected(String),
    /// Reserved, but no external call is permitted yet.
    Claimed {
        token: i64,
        until: SystemTime,
    },
    /// A submit may be in flight or its reply lost. Never automatically replay.
    Unconfirmed {
        token: i64,
    },
    /// Out of safe retry attempts.
    Stalled(String),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct Job {
    pub id: JobId,
    /// Failed or successful submissions since the job was queued or retried.
    pub attempts: u32,
    pub state: JobState,
    submission: Submission,
    stores: BTreeMap<StoreId, StoreOutcome>,
}

impl Job {
    pub(crate) fn store_statuses(&self) -> impl Iterator<Item = (StoreId, StoreStatus)> {
        self.stores.iter().map(|(store, outcome)| {
            let state = match &self.state {
                JobState::Queued { .. } | JobState::Claimed { .. } => StoreState::Queued,
                JobState::Unconfirmed { .. } => StoreState::Unconfirmed,
                JobState::Rejected(reason) => StoreState::Rejected(reason.clone()),
                JobState::Stalled(reason) => StoreState::Stalled(reason.clone()),
                JobState::Accepted(_) => match outcome {
                    StoreOutcome::Processing => StoreState::Submitted,
                    StoreOutcome::Live => StoreState::Live,
                    StoreOutcome::TakenDown => StoreState::TakenDown,
                    StoreOutcome::Rejected(reason) => StoreState::Rejected(reason.clone()),
                },
            };
            (
                store.clone(),
                StoreStatus {
                    version: self.submission.version,
                    action: self.submission.action,
                    state,
                },
            )
        })
    }

    pub(crate) fn finish(
        &mut self,
        result: Result<PartnerRef, PartnerError>,
        now: SystemTime,
        policy: RetryPolicy,
        token: i64,
    ) {
        self.state = match result {
            Err(PartnerError::Unknown(_)) => JobState::Unconfirmed { token },
            Ok(reference) => JobState::Accepted(reference),
            Err(PartnerError::Rejected(reason)) => JobState::Rejected(reason),
            Err(PartnerError::Temporary(reason)) if self.attempts >= policy.max_attempts => {
                JobState::Stalled(reason)
            }
            Err(PartnerError::Temporary(reason)) => {
                match now.checked_add(policy.delay(self.attempts)) {
                    Some(not_before) => JobState::Queued {
                        not_before,
                        last_error: Some(reason),
                    },
                    None => JobState::Stalled(reason),
                }
            }
        };
    }

    // Polls and webhooks can arrive in either order. Without a partner sequence
    // number the first terminal outcome wins for each store on this submission.
    pub(crate) fn record(&mut self, reports: &[StoreReport]) {
        for report in reports {
            if let Some(outcome @ StoreOutcome::Processing) = self.stores.get_mut(&report.store) {
                *outcome = report.outcome.clone();
            }
        }
    }

    pub(crate) fn needs_poll(&self) -> bool {
        self.stores.values().any(|o| *o == StoreOutcome::Processing)
    }

    pub fn submission(&self) -> &Submission {
        &self.submission
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreState {
    Queued,
    Unconfirmed,
    /// Accepted by the partner, not yet confirmed by the store.
    Submitted,
    Live,
    TakenDown,
    Rejected(String),
    Stalled(String),
}

/// The latest delivery of a release to one store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStatus {
    pub version: u32,
    pub action: Action,
    pub state: StoreState,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnqueueError {
    #[error("the tenant ID, the release ID, the ERN message and the store list must not be empty")]
    Incomplete,
    #[error("version {version} is not newer than version {latest}, already queued or sent")]
    VersionNotNewer { version: u32, latest: u32 },
    #[error("this release was already delivered; send an update")]
    AlreadyDelivered,
    #[error("there is no delivery of this release to update or take down")]
    NothingDelivered,
    #[error("a takedown of this release is already queued or sent")]
    AlreadyTakenDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RetryError {
    #[error("only a stalled delivery can be retried")]
    NotStalled,
    #[error("a later delivery of this release replaces this one")]
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReportError {
    #[error("no delivery has this partner reference")]
    UnknownReference,
}

pub struct Queue<P> {
    partner: P,
    policy: RetryPolicy,
    /// In enqueue order.
    pub(crate) jobs: Vec<Job>,
}

impl<P> Queue<P> {
    pub fn new(partner: P, policy: RetryPolicy) -> Self {
        Self {
            partner,
            policy,
            jobs: Vec::new(),
        }
    }

    pub fn partner(&self) -> &P {
        &self.partner
    }

    pub fn job(&self, tenant_id: &str, id: JobId) -> Option<&Job> {
        self.jobs
            .iter()
            .find(|job| job.id == id)
            .filter(|job| job.submission.tenant_id == tenant_id)
    }

    /// Jobs of a release that were not rejected, oldest first.
    fn standing<'a>(
        &'a self,
        tenant_id: &'a str,
        release_id: &'a str,
    ) -> impl Iterator<Item = &'a Job> {
        self.jobs.iter().filter(move |job| {
            job.submission.tenant_id == tenant_id
                && job.submission.release_id == release_id
                && !matches!(job.state, JobState::Rejected(_))
        })
    }

    // Recheck before sending: an earlier queued release may have been rejected.
    pub(crate) fn validate_targets(
        &self,
        before: usize,
        tenant: &str,
        release: &str,
        action: Action,
        stores: &[StoreId],
    ) -> Result<(), EnqueueError> {
        let earlier = self.jobs[..before].iter().rev().filter(|job| {
            job.submission.tenant_id == tenant
                && job.submission.release_id == release
                && !matches!(job.state, JobState::Rejected(_))
        });
        if action != Action::NewRelease && earlier.clone().next().is_none() {
            return Err(EnqueueError::NothingDelivered);
        }
        for store in stores {
            let previous = earlier
                .clone()
                .find(|job| job.stores.contains_key(store))
                .map(|job| job.submission.action);
            match (action, previous) {
                (Action::Takedown, None) => return Err(EnqueueError::NothingDelivered),
                (Action::Takedown, Some(Action::Takedown)) => {
                    return Err(EnqueueError::AlreadyTakenDown);
                }
                (Action::NewRelease, Some(Action::NewRelease | Action::Update)) => {
                    return Err(EnqueueError::AlreadyDelivered);
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn enqueue(&mut self, delivery: Delivery, now: SystemTime) -> Result<JobId, EnqueueError> {
        self.enqueue_as(delivery, now, JobId(self.jobs.len() as i64))
    }

    pub(crate) fn enqueue_as(
        &mut self,
        delivery: Delivery,
        now: SystemTime,
        id: JobId,
    ) -> Result<JobId, EnqueueError> {
        if delivery.tenant_id.trim().is_empty()
            || delivery.release_id.trim().is_empty()
            || delivery.ern_xml.trim().is_empty()
            || delivery.stores.is_empty()
            || delivery.stores.iter().any(|s| s.0.trim().is_empty())
        {
            return Err(EnqueueError::Incomplete);
        }
        let latest = self
            .standing(&delivery.tenant_id, &delivery.release_id)
            .last();
        let latest_version = self
            .standing(&delivery.tenant_id, &delivery.release_id)
            .map(|job| job.submission.version)
            .max();
        match (delivery.action, latest, latest_version) {
            (Action::NewRelease, None, _) => {}
            (Action::Update | Action::Takedown, None, _) => {
                return Err(EnqueueError::NothingDelivered);
            }
            // A takedown names the version it removes or a later one.
            (Action::Takedown, _, Some(latest)) if delivery.version >= latest => {}
            (_, _, Some(latest)) if delivery.version <= latest => {
                return Err(EnqueueError::VersionNotNewer {
                    version: delivery.version,
                    latest,
                });
            }
            (Action::NewRelease, Some(job), _) if job.submission.action != Action::Takedown => {
                return Err(EnqueueError::AlreadyDelivered);
            }
            _ => {}
        }

        self.validate_targets(
            self.jobs.len(),
            &delivery.tenant_id,
            &delivery.release_id,
            delivery.action,
            &delivery.stores,
        )?;
        let stores = delivery
            .stores
            .iter()
            .map(|store| (store.clone(), StoreOutcome::Processing))
            .collect::<BTreeMap<_, _>>();
        self.jobs.push(Job {
            id,
            attempts: 0,
            state: JobState::Queued {
                not_before: now,
                last_error: None,
            },
            submission: Submission {
                idempotency_key: format!(
                    "{}:{}:{}:{}:{}",
                    delivery.tenant_id.len(),
                    delivery.tenant_id,
                    delivery.release_id,
                    delivery.version,
                    id.0
                ),
                tenant_id: delivery.tenant_id,
                release_id: delivery.release_id,
                version: delivery.version,
                action: delivery.action,
                stores: stores.keys().cloned().collect(),
                ern_xml: delivery.ern_xml,
                assets: delivery.assets,
            },
            stores,
        });
        Ok(id)
    }

    /// Sends every job that is due, and returns the ones it tried.
    pub fn run_due(&mut self, now: SystemTime) -> Vec<JobId>
    where
        P: PartnerClient,
    {
        let mut tried = Vec::new();
        for index in 0..self.jobs.len() {
            let job = &self.jobs[index];
            let JobState::Queued { not_before, .. } = job.state else {
                continue;
            };
            let waits_for_earlier = self.jobs[..index].iter().any(|earlier| {
                earlier.submission.tenant_id == job.submission.tenant_id
                    && earlier.submission.release_id == job.submission.release_id
                    && matches!(
                        earlier.state,
                        JobState::Queued { .. }
                            | JobState::Unconfirmed { .. }
                            | JobState::Claimed { .. }
                    )
            });
            if not_before > now || waits_for_earlier {
                continue;
            }
            let submission = &job.submission;
            if let Err(error) = self.validate_targets(
                index,
                &submission.tenant_id,
                &submission.release_id,
                submission.action,
                &submission.stores,
            ) {
                self.jobs[index].state = JobState::Rejected(error.to_string());
                continue;
            }
            let result = self.partner.submit(submission);
            let job = &mut self.jobs[index];
            job.attempts += 1;
            job.finish(result, now, self.policy, 0);
            tried.push(job.id);
        }
        tried
    }

    /// Queues a stalled delivery again, with the same idempotency key.
    pub fn retry(&mut self, tenant_id: &str, id: JobId, now: SystemTime) -> Result<(), RetryError> {
        let Some(job) = self.job(tenant_id, id) else {
            return Err(RetryError::NotStalled);
        };
        let JobState::Stalled(reason) = &job.state else {
            return Err(RetryError::NotStalled);
        };
        let reason = reason.clone();
        if self
            .standing(tenant_id, &job.submission.release_id)
            .any(|later| later.id.0 > id.0)
        {
            return Err(RetryError::Superseded);
        }
        let job = self.jobs.iter_mut().find(|job| job.id == id).unwrap();
        job.attempts = 0;
        job.state = JobState::Queued {
            not_before: now,
            last_error: Some(reason),
        };
        Ok(())
    }

    /// Records what the partner says about an accepted delivery (a webhook or a
    /// poll). Stores the delivery did not name are ignored.
    pub fn apply_report(
        &mut self,
        tenant_id: &str,
        reference: &PartnerRef,
        reports: &[StoreReport],
    ) -> Result<(), ReportError> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| {
                job.submission.tenant_id == tenant_id
                    && matches!(&job.state, JobState::Accepted(r) if r == reference)
            })
            .ok_or(ReportError::UnknownReference)?;
        job.record(reports);
        Ok(())
    }

    /// Asks the partner about every accepted delivery that a store has not yet
    /// answered. A failed question is returned and asked again next time.
    pub fn poll(&mut self) -> Vec<(JobId, PartnerError)>
    where
        P: PartnerClient,
    {
        let mut failed = Vec::new();
        for job in &mut self.jobs {
            let JobState::Accepted(reference) = &job.state else {
                continue;
            };
            if !job.needs_poll() {
                continue;
            }
            match self.partner.status(&job.submission.tenant_id, reference) {
                Ok(reports) => job.record(&reports),
                Err(error) => failed.push((job.id, error)),
            }
        }
        failed
    }

    /// Per store, where the latest delivery of this release stands.
    pub fn release_status(
        &self,
        tenant_id: &str,
        release_id: &str,
    ) -> BTreeMap<StoreId, StoreStatus> {
        let mut statuses = BTreeMap::new();
        for job in &self.jobs {
            if job.submission.tenant_id != tenant_id || job.submission.release_id != release_id {
                continue;
            }
            statuses.extend(job.store_statuses());
        }
        statuses
    }
}
