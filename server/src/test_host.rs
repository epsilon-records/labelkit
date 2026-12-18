//! In-process adapter for private test hosts only (feature `test-host`).
//! Use a disposable migrated database with a queue drained exclusively by a fake
//! partner. A TestMessage is still a queued job. Never share a live worker.
//! Start a fresh queue for this worker version. Never attach older consumers
//! or import pending legacy jobs with arbitrary asset locations.
//!
//! The caller owns session issuance, cookie transport, request integrity and
//! server-side retention of the opaque review between the two operations.
//! Supply two independent connections to the same database. The session
//! connection must be able to lock label sessions and orgs for shared reads.
//! The queue connection needs the restricted worker role and SET ROLE
//! labelkit_app. Bound waits on both connections before calling the adapter.
//!
//! No route, session minting, partner selection or submission. The host supplies
//! its configured canonical domain and a separate session reader, never session
//! table privileges on the queue worker.
use crate::{CatalogueRelease, DeliveryFacts, JobId, StorageError, StoreId, ern};
use postgres::{Client, IsolationLevel, Transaction};
use sha2::{Digest, Sha256};
use std::time::SystemTime;

pub struct TestHost<'a> {
    pub domain: &'a str,
    pub sessions: &'a mut Client,
    pub worker: &'a mut Client,
}

/// Retained by the host, never decoded from a confirmation request.
pub struct Review(pub(crate) CatalogueRelease);

impl Review {
    pub fn inputs(&self) -> (u32, &serde_json::Value, &DeliveryFacts) {
        self.0.review()
    }
}

impl TestHost<'_> {
    // Match resolveLabelSession's host, expiry and idle rules. This test
    // action does not extend the session. Hold the session and domain stable
    // for this operation only, never across the user's review interval.
    pub(crate) fn authenticated<T>(
        &mut self,
        cookie: &str,
        run: impl FnOnce(Transaction<'_>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if cookie.len() != 43
            || !cookie
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(StorageError::Catalogue);
        }
        let hash = Sha256::digest(cookie.as_bytes());
        let mut auth = self.sessions.transaction()?;
        let session = auth
            .query_opt(
                "SELECT s.user_id::text,s.org_id::text
             FROM public.label_sessions s JOIN public.orgs o ON o.id=s.org_id
             WHERE s.id_hash=encode($1,'hex') AND s.host=$2 AND o.custom_domain=s.host
               AND s.revoked_at IS NULL AND o.closed_at IS NULL
               AND s.expires_at > clock_timestamp()
               AND s.last_used_at > clock_timestamp() - interval '10081 minutes'
             FOR SHARE OF s,o",
                &[&hash.as_slice(), &self.domain],
            )?
            .ok_or(StorageError::Catalogue)?;
        let actor: String = session.try_get(0)?;
        let pin: String = session.try_get(1)?;
        let mut tx = self
            .worker
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()?;
        tx.query_one(
            "SELECT set_config('request.jwt.claim.sub',$1,true),set_config('app.pinned_org',$2,true)",
            &[&actor,&pin])?;
        // CatalogueRelease reloads current onboarded owner access under RLS.
        run(tx)
    }

    pub fn review(&mut self, cookie: &str, release: &str) -> Result<Review, StorageError> {
        self.authenticated(cookie, |mut tx| {
            CatalogueRelease::load(&mut tx, release).map(Review)
        })
    }

    pub fn confirm_test_enqueue(
        &mut self,
        cookie: &str,
        review: &Review,
        confirmed_version: u32,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        let (version, source, _) = review.inputs();
        if version != confirmed_version {
            return Err(StorageError::Catalogue);
        }
        self.authenticated(cookie, |tx| {
            let message_id = format!(
                "test-{}-{version}",
                source["release"]["id"]
                    .as_str()
                    .ok_or(StorageError::Catalogue)?
            );
            review.0.enqueue_test(
                tx,
                &ern::Header {
                    sender_dpid: "PADPIDATESTONLY",
                    recipient_dpid: "PADPIDATESTRECIPIENT",
                    message_id: &message_id,
                    created: now.into(),
                },
                vec![StoreId("fake".into())],
                now,
            )
        })
    }
}

#[cfg(feature = "test-host")]
pub use crate::catalogue::owner_page::OwnerPage;
