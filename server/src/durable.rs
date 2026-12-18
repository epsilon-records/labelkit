//! Synchronous PostgreSQL queue. Use schema.sql once, then a dedicated
//! non-BYPASSRLS worker connection per handle, at READ COMMITTED.
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use crate::*;
use postgres::{Client, Transaction, types::Json};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error(transparent)]
    Metadata(#[from] ern::Invalid),
    #[error(transparent)]
    Database(#[from] postgres::Error),
    #[error(transparent)]
    Enqueue(#[from] EnqueueError),
    #[error(transparent)]
    Retry(#[from] RetryError),
    #[error(transparent)]
    Report(#[from] ReportError),
    #[error("unknown job or wrong tenant")]
    UnknownJob,
    #[error("catalogue release unavailable or changed")]
    Catalogue,
    #[error("claim expired or already resolved")]
    Stale,
    #[error("invalid claim duration")]
    InvalidLease,
}

#[derive(Debug)]
pub struct Claim {
    id: JobId,
    token: i64,
}

/// Only after confirming the external outcome independently.
pub enum Resolution {
    Accepted(PartnerRef),
    Rejected(String),
}

/// Bound to a canonical tenant from trusted server context.
pub struct DurableQueue {
    db: Client,
    tenant: String,
    policy: RetryPolicy,
}

fn next_id(tx: &mut Transaction<'_>) -> Result<i64, StorageError> {
    Ok(tx
        .query_one("SELECT nextval('delivery.ids')", &[])?
        .try_get(0)?)
}

fn locked_job(tx: &mut Transaction<'_>, tenant: &str, id: JobId) -> Result<Job, StorageError> {
    Ok(tx
        .query_opt(
            "SELECT payload FROM delivery.jobs WHERE tenant=$1 AND id=$2 FOR UPDATE",
            &[&tenant, &id.0],
        )?
        .ok_or(StorageError::UnknownJob)?
        .try_get::<_, Json<Job>>(0)?
        .0)
}

fn save(tx: &mut Transaction<'_>, job: &Job) -> Result<(), StorageError> {
    let n = tx.execute(
        "UPDATE delivery.jobs SET payload=$1 WHERE tenant=$2 AND id=$3",
        &[&Json(job), &job.submission().tenant_id, &job.id.0],
    )?;
    if n != 1 {
        return Err(StorageError::UnknownJob);
    }
    Ok(())
}

impl DurableQueue {
    /// Freeze the validated TestMessage before entering the normal enqueue
    /// path. Retries read the stored submission, never the current catalogue.
    /// For development with fake partners only. No asset package or deals.
    pub fn enqueue_test_release(
        &mut self,
        snapshot: &ern::Snapshot,
        header: &ern::Header<'_>,
        version: u32,
        stores: Vec<StoreId>,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        let ern_xml = snapshot.generate(&self.tenant, header)?;
        self.enqueue(
            Delivery {
                tenant_id: self.tenant.clone(),
                release_id: snapshot.release_id().into(),
                version,
                action: Action::NewRelease,
                stores,
                ern_xml,
                assets: vec![],
            },
            now,
        )
    }

    pub fn new(db: Client, tenant: String, policy: RetryPolicy) -> Self {
        Self { db, tenant, policy }
    }

    fn transaction(&mut self) -> Result<Transaction<'_>, StorageError> {
        let mut tx = self
            .db
            .build_transaction()
            .isolation_level(postgres::IsolationLevel::ReadCommitted)
            .start()?;
        tx.query_one(
            "SELECT set_config('app.pinned_org', $1, true)",
            &[&self.tenant],
        )?;
        Ok(tx)
    }

    // Serialize even the first enqueue of a release. Always read after taking
    // the lock. Hash collisions only serialize unrelated releases.
    pub(crate) fn lock_release(
        tx: &mut Transaction<'_>,
        tenant: &str,
        release: &str,
    ) -> Result<(), StorageError> {
        tx.query_one(
            "SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))",
            &[&tenant, &release],
        )?;
        Ok(())
    }

    pub(crate) fn history(
        tx: &mut Transaction<'_>,
        tenant: &str,
        release: &str,
    ) -> Result<Queue<()>, StorageError> {
        Self::lock_release(tx, tenant, release)?;
        let mut q = Queue::new((), RetryPolicy::default());
        for row in tx.query(
            "SELECT payload FROM delivery.jobs WHERE tenant=$1 AND release=$2 ORDER BY id FOR UPDATE",
            &[&tenant, &release],
        )? {
            q.jobs.push(row.try_get::<_, Json<Job>>(0)?.0);
        }
        Ok(q)
    }

    pub fn enqueue(&mut self, delivery: Delivery, now: SystemTime) -> Result<JobId, StorageError> {
        // Only the approved catalogue path may persist media references.
        if !delivery.assets.is_empty() {
            return Err(StorageError::Catalogue);
        }
        if delivery.tenant_id != self.tenant {
            return Err(StorageError::UnknownJob);
        }
        let mut tx = self.transaction()?;
        let mut q = Self::history(&mut tx, &delivery.tenant_id, &delivery.release_id)?;
        let id = Self::insert(&mut tx, &mut q, delivery, now)?;
        tx.commit()?;
        Ok(id)
    }

    pub(crate) fn insert(
        tx: &mut Transaction<'_>,
        q: &mut Queue<()>,
        delivery: Delivery,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        let id = q.enqueue_as(delivery, now, JobId(next_id(tx)?))?;
        let job = q.jobs.last().unwrap();
        tx.execute(
            "INSERT INTO delivery.jobs (tenant, release, id, payload) VALUES ($1,$2,$3,$4)",
            &[
                &job.submission().tenant_id,
                &job.submission().release_id,
                &id.0,
                &Json(job),
            ],
        )?;
        Ok(id)
    }

    pub fn job(&mut self, id: JobId) -> Result<Job, StorageError> {
        let tenant = self.tenant.clone();
        let mut tx = self.transaction()?;
        let row = tx
            .query_opt(
                "SELECT payload FROM delivery.jobs WHERE tenant=$1 AND id=$2",
                &[&tenant, &id.0],
            )?
            .ok_or(StorageError::UnknownJob)?;
        Ok(row.try_get::<_, Json<Job>>(0)?.0)
    }

    pub fn release_status(
        &mut self,
        release: &str,
    ) -> Result<BTreeMap<StoreId, StoreStatus>, StorageError> {
        let tenant = self.tenant.clone();
        let mut tx = self.transaction()?;
        Ok(Self::history(&mut tx, &tenant, release)?.release_status(&tenant, release))
    }

    pub fn retry(&mut self, id: JobId, now: SystemTime) -> Result<(), StorageError> {
        let job = self.job(id)?;
        let tenant = &job.submission().tenant_id;
        let mut tx = self.transaction()?;
        let mut q = Self::history(&mut tx, tenant, &job.submission().release_id)?;
        q.retry(tenant, id, now)?;
        save(&mut tx, q.job(tenant, id).unwrap())?;
        tx.commit()?;
        Ok(())
    }

    /// Reserve one due submission. Expired reservations are safe to reclaim.
    pub fn claim(
        &mut self,
        now: SystemTime,
        lease: Duration,
    ) -> Result<Option<Claim>, StorageError> {
        let until = now
            .checked_add(lease)
            .filter(|t| *t > now)
            .ok_or(StorageError::InvalidLease)?;
        let tenant = self.tenant.clone();
        let releases = self.transaction()?.query(
            "SELECT release FROM delivery.jobs
             WHERE tenant=$1 AND payload->'state' ?| array['Queued','Claimed']
             GROUP BY release ORDER BY min(id)",
            &[&tenant],
        )?;
        for row in releases {
            let release: String = row.try_get(0)?;
            let mut tx = self.transaction()?;
            let mut q = Self::history(&mut tx, &tenant, &release)?;
            for index in 0..q.jobs.len() {
                let job = &q.jobs[index];
                match job.state {
                    JobState::Queued { not_before, .. } if not_before <= now => (),
                    JobState::Claimed { until, .. } if until <= now => (),
                    JobState::Queued { .. }
                    | JobState::Claimed { .. }
                    | JobState::Unconfirmed { .. } => break,
                    _ => continue,
                }
                let s = job.submission();
                if let Err(e) = q.validate_targets(index, &tenant, &release, s.action, &s.stores) {
                    q.jobs[index].state = JobState::Rejected(e.to_string());
                    save(&mut tx, &q.jobs[index])?;
                    continue;
                }
                let token = next_id(&mut tx)?;
                let job = &mut q.jobs[index];
                job.state = JobState::Claimed { token, until };
                save(&mut tx, job)?;
                tx.commit()?;
                return Ok(Some(Claim { id: job.id, token }));
            }
            tx.commit()?;
        }
        Ok(None)
    }

    // Single-job transitions never acquire a release lock after a row lock.
    fn change<T>(
        &mut self,
        id: JobId,
        edit: impl FnOnce(&mut Job) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let tenant = self.tenant.clone();
        let mut tx = self.transaction()?;
        let mut job = locked_job(&mut tx, &tenant, id)?;
        let result = edit(&mut job)?;
        save(&mut tx, &job)?;
        tx.commit()?;
        Ok(result)
    }

    /// Commit the uncertainty boundary before any external I/O. A crash or
    /// failed result commit leaves the job blocked for reconciliation.
    pub fn submit(
        &mut self,
        claim: Claim,
        partner: &impl PartnerClient,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        self.send_claim(claim, partner, || now, None)
    }

    /// Stage only immutable, verified bytes. A reclaimed lease can repeat
    /// staging but only the winning claim can cross the submit boundary.
    /// Supply a trusted clock, sampled again after staging and lock waits.
    pub fn submit_test_media(
        &mut self,
        claim: Claim,
        fake: &impl TestStorage,
        clock: impl Fn() -> SystemTime,
    ) -> Result<JobId, StorageError> {
        let job = self.job(claim.id)?;
        Self::check_claim(&job, &claim, clock())?;
        let submission = job.submission();
        if submission.assets.is_empty() {
            return Err(StorageError::Catalogue);
        }
        let files = {
            let mut tx = self.transaction()?;
            Self::lock_release(&mut tx, &submission.tenant_id, &submission.release_id)?;
            media::current(&mut tx, submission)
        };
        let staged = match files {
            Ok(files) => media::transfer(fake, submission, files),
            Err(StorageError::Catalogue | StorageError::Metadata(_)) => Err(TransferError::Invalid),
            Err(error) => return Err(error),
        };
        self.send_claim(claim, fake, clock, Some((submission, staged)))
    }

    fn check_claim(job: &Job, claim: &Claim, now: SystemTime) -> Result<(), StorageError> {
        if matches!(job.state, JobState::Claimed {token,until} if token==claim.token && now < until)
        {
            Ok(())
        } else {
            Err(StorageError::Stale)
        }
    }

    fn send_claim(
        &mut self,
        claim: Claim,
        partner: &impl PartnerClient,
        clock: impl Fn() -> SystemTime,
        prepared: Option<(&Submission, Result<(), TransferError>)>,
    ) -> Result<JobId, StorageError> {
        let Claim { id, token } = claim;
        let policy = self.policy;
        let tenant = self.tenant.clone();
        let mut tx = self.transaction()?;
        // Use the same lock order as enqueue. No locks span fake I/O.
        if let Some((submission, _)) = &prepared {
            Self::lock_release(&mut tx, &submission.tenant_id, &submission.release_id)?;
        }
        let mut job = locked_job(&mut tx, &tenant, id)?;
        Self::check_claim(&job, &claim, clock())?;
        let submission = job.submission().clone();
        job.attempts += 1;
        if let Some((expected, staged)) = prepared {
            if expected != &submission {
                return Err(StorageError::Stale);
            }
            let failure = match staged {
                Err(TransferError::Temporary) => {
                    Some(PartnerError::Temporary("test staging unavailable".into()))
                }
                Err(TransferError::Invalid) => {
                    Some(PartnerError::Rejected("invalid test media".into()))
                }
                Ok(()) => match media::current(&mut tx, &submission) {
                    Ok(_) => None,
                    Err(StorageError::Catalogue | StorageError::Metadata(_)) => {
                        Some(PartnerError::Rejected("test approval changed".into()))
                    }
                    Err(error) => return Err(error),
                },
            };
            if let Some(error) = failure {
                job.finish(Err(error), clock(), policy, token);
                save(&mut tx, &job)?;
                tx.commit()?;
                return Ok(id);
            }
        } else if !submission.assets.is_empty() {
            return Err(StorageError::Catalogue);
        }
        Self::check_claim(&job, &claim, clock())?;
        job.state = JobState::Unconfirmed { token };
        save(&mut tx, &job)?;
        tx.commit()?;
        let result = partner.submit(&submission);
        let result = if submission.assets.is_empty() {
            result
        } else {
            media::safe_reply(result)
        };
        self.change(id, |job| {
            if job.state != (JobState::Unconfirmed { token }) {
                return Err(StorageError::Stale);
            }
            job.finish(result, clock(), policy, token);
            Ok(id)
        })
    }

    /// Discover submissions needing investigation after a restart. This can
    /// include live calls. Never infer rejection from age or a missing reply.
    pub fn unconfirmed(&mut self) -> Result<Vec<Job>, StorageError> {
        let tenant = self.tenant.clone();
        let rows = self.transaction()?.query(
            "SELECT payload FROM delivery.jobs
             WHERE tenant=$1 AND payload->'state' ? 'Unconfirmed' ORDER BY id",
            &[&tenant],
        )?;
        let mut jobs = Vec::new();
        for row in rows {
            jobs.push(row.try_get::<_, Json<Job>>(0)?.0);
        }
        Ok(jobs)
    }

    /// Requires a definitive partner result for this exact submission and
    /// assurance that no outstanding call can change that result.
    pub fn reconcile(
        &mut self,
        id: JobId,
        token: i64,
        outcome: Resolution,
    ) -> Result<(), StorageError> {
        self.change(id, |job| {
            if job.state != (JobState::Unconfirmed { token }) {
                return Err(StorageError::Stale);
            }
            job.state = match outcome {
                Resolution::Accepted(reference) => JobState::Accepted(reference),
                Resolution::Rejected(reason) => JobState::Rejected(reason),
            };
            Ok(())
        })
    }

    pub fn apply_report(
        &mut self,
        reference: &PartnerRef,
        reports: &[StoreReport],
    ) -> Result<(), StorageError> {
        let tenant = self.tenant.clone();
        let row = self
            .transaction()?
            .query_opt(
                "SELECT id FROM delivery.jobs WHERE tenant=$1 AND reference=$2",
                &[&tenant, &reference.0],
            )?
            .ok_or(ReportError::UnknownReference)?;
        self.change(JobId(row.try_get(0)?), |job| {
            job.record(reports);
            Ok(())
        })
    }

    pub fn poll(
        &mut self,
        partner: &impl PartnerClient,
    ) -> Result<Vec<(JobId, PartnerError)>, StorageError> {
        let tenant = self.tenant.clone();
        let rows = self.transaction()?.query(
            "SELECT payload FROM delivery.jobs WHERE tenant=$1 AND reference IS NOT NULL",
            &[&tenant],
        )?;
        let mut failed = Vec::new();
        for row in rows {
            let job = row.try_get::<_, Json<Job>>(0)?.0;
            if !job.needs_poll() {
                continue;
            }
            if let JobState::Accepted(reference) = job.state {
                match partner.status(&tenant, &reference) {
                    Ok(reports) => self.apply_report(&reference, &reports)?,
                    Err(error) => failed.push((job.id, error)),
                }
            }
        }
        Ok(failed)
    }
}
