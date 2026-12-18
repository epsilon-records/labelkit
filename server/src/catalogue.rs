//! Internal bridge for an authenticated worker transaction. The trusted host
//! must bind request.jwt.claim.sub and app.pinned_org transaction-locally
//! after authentication (as in scoped.ts). Never expose SQL or settings to a
//! request. The worker needs SET ROLE labelkit_app, not catalogue grants.
//! No route or authentication transport is installed by this crate.
use crate::{Action, Delivery, DurableQueue, JobId, StorageError, StoreId, ern};
use postgres::Transaction;
use std::time::SystemTime;

/// Opaque review of one owner's exact version, including child rows.
/// Neither the version nor the approved facts come from the enqueue request.
#[derive(PartialEq)]
pub struct CatalogueRelease {
    actor: String,
    tenant: String,
    release: String,
    version: u32,
    snapshot: String,
}

impl CatalogueRelease {
    pub fn load(tx: &mut Transaction<'_>, release: &str) -> Result<Self, StorageError> {
        // Fresh visibility after waiting for queue locks is essential. Reject
        // privileged workers as well as privileged catalogue readers.
        let mut read = tx.transaction()?;
        let check_role = |read: &mut Transaction<'_>| {
            if read
                .query_opt(
                    "SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=current_user
                 AND NOT rolsuper AND NOT rolbypassrls
                 AND current_setting('transaction_isolation')='read committed'
                 AND current_setting('row_security')='on'",
                    &[],
                )?
                .is_none()
            {
                return Err(StorageError::Catalogue);
            }
            Ok(())
        };
        check_role(&mut read)?;
        read.batch_execute("SET LOCAL ROLE labelkit_app")?;
        check_role(&mut read)?;
        let row = read
            .query_opt(include_str!("catalogue.sql"), &[&release])?
            .ok_or(StorageError::Catalogue)?;
        // Restore the private queue role without resetting to a session owner.
        read.rollback()?;
        let version = row
            .try_get::<_, Option<String>>(3)?
            .and_then(|v| v.parse().ok())
            .filter(|v| *v > 0)
            .ok_or(ern::Invalid("release.delivery_version"))?;
        let result = Self {
            actor: row.try_get(0)?,
            tenant: row.try_get(1)?,
            release: row.try_get(2)?,
            version,
            snapshot: row.try_get(4)?,
        };
        result.parse()?.validate(&result.tenant)?;
        Ok(result)
    }

    fn parse(&self) -> Result<ern::Snapshot, StorageError> {
        serde_json::from_str(&self.snapshot)
            .map_err(|_| ern::Invalid("catalogue fields or approvals").into())
    }

    /// Consumes a dedicated, freshly scoped transaction. Any failure rolls
    /// back the insert. The final statement snapshot is the authorization
    /// point, after all queue lock waits, including the actual insert.
    pub fn enqueue_test(
        &self,
        mut tx: Transaction<'_>,
        header: &ern::Header<'_>,
        stores: Vec<StoreId>,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        let mut history = DurableQueue::history(&mut tx, &self.tenant, &self.release)?;
        if Self::load(&mut tx, &self.release)? != *self {
            return Err(StorageError::Catalogue);
        }
        let delivery = Delivery {
            tenant_id: self.tenant.clone(),
            release_id: self.release.clone(),
            version: self.version,
            action: Action::NewRelease,
            stores,
            ern_xml: self.parse()?.generate(&self.tenant, header)?,
            assets: vec![],
        };
        let id = DurableQueue::insert(&mut tx, &mut history, delivery, now)?;
        if Self::load(&mut tx, &self.release)? != *self {
            return Err(StorageError::Catalogue);
        }
        tx.commit()?;
        Ok(id)
    }
}
