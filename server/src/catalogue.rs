//! Internal bridge for an authenticated worker transaction. The trusted host
//! must bind request.jwt.claim.sub and app.pinned_org transaction-locally
//! after authentication (as in scoped.ts). Never expose SQL or settings to a
//! request. The worker needs SET ROLE labelkit_app, not catalogue grants.
//! No route or authentication transport is installed by this crate.
use crate::{Action, Delivery, DurableQueue, JobId, StorageError, StoreId, ern};
use postgres::{Transaction, types::Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::SystemTime;

/// Only missing ERN fields are writable. No actor, tenant, credit approval
/// or version can be supplied through this type.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeliveryFacts {
    pub metadata_language: String,
    pub parental_warning: String,
    pub display_artist_name: String,
    pub recordings: BTreeMap<String, RecordingFacts>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RecordingFacts {
    pub recording_type: String,
    pub metadata_language: Option<String>,
    pub parental_warning: String,
    pub display_artist_name: String,
}

impl DeliveryFacts {
    fn complete(&self, mut source: Value, tenant: &str) -> Result<ern::Snapshot, StorageError> {
        crate::media::manifest(&source)?;
        source.as_object_mut().unwrap().remove("media");
        source.as_object_mut().unwrap().remove("selection");
        let r = &mut source["release"];
        r["metadataLanguage"] = self.metadata_language.clone().into();
        r["parentalWarning"] = self.parental_warning.clone().into();
        r["displayArtistName"] = self.display_artist_name.clone().into();
        let rows = source["recordings"]
            .as_array_mut()
            .filter(|rows| rows.len() == self.recordings.len())
            .ok_or(ern::Invalid("recording facts"))?;
        for row in rows {
            let facts = row["id"]
                .as_str()
                .and_then(|id| self.recordings.get(id))
                .ok_or(ern::Invalid("recording facts"))?;
            row["recordingType"] = facts.recording_type.clone().into();
            row["metadataLanguage"] = facts.metadata_language.clone().into();
            row["parentalWarning"] = facts.parental_warning.clone().into();
            row["displayArtistName"] = facts.display_artist_name.clone().into();
        }
        let snapshot: ern::Snapshot = serde_json::from_value(source)
            .map_err(|_| ern::Invalid("catalogue fields or approvals"))?;
        snapshot.validate(tenant)?;
        Ok(snapshot)
    }
}

#[derive(PartialEq)]
struct Approval {
    actor: String,
    version: u32,
    source: Value,
    facts: DeliveryFacts,
}

/// Explicit owner choices. Desktop IDs are local to the selected catalogue,
/// never inferred from web IDs. No keys, hashes or verification flags accepted.
#[derive(Serialize)]
pub struct MediaSelection {
    pub desktop_release: String,
    pub cover: String,
    /// Web recording UUID to a specific verified master.
    pub masters: BTreeMap<String, MasterSelection>,
}

#[derive(Serialize)]
#[serde(tag = "kind")]
pub enum MasterSelection {
    Web { id: String },
    Desktop { id: String, owner: String },
}

/// An opaque read token binds approval to the current source and previous
/// revision. A stale editor cannot overwrite a newer approval.
#[derive(PartialEq)]
pub struct CatalogueDraft {
    actor: String,
    tenant: String,
    release: String,
    source: Value,
    latest: Option<Approval>,
}

impl CatalogueDraft {
    pub fn load(tx: &mut Transaction<'_>, release: &str) -> Result<Self, StorageError> {
        Self::read(tx, release, None)
    }

    /// Use for first approval or to replace an earlier selection. Approval
    /// re-reads both the same choices and the previous version under lock.
    pub fn select(
        tx: &mut Transaction<'_>,
        release: &str,
        selection: &MediaSelection,
    ) -> Result<Self, StorageError> {
        let choices = serde_json::to_value(selection).map_err(|_| StorageError::Catalogue)?;
        let draft = Self::read(tx, release, Some(&choices))?;
        crate::media::manifest(&draft.source)?;
        Ok(draft)
    }

    fn read(
        tx: &mut Transaction<'_>,
        release: &str,
        selection: Option<&Value>,
    ) -> Result<Self, StorageError> {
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
        let latest = read
            .query_opt(
                "SELECT version, source, facts, approved_by::text FROM delivery.versions
             WHERE tenant::text=current_setting('app.pinned_org',true) AND release=$1::text::uuid
             ORDER BY version DESC LIMIT 1",
                &[&release],
            )?
            .map(|r| -> Result<_, StorageError> {
                Ok(Approval {
                    actor: r.try_get(3)?,
                    version: u32::try_from(r.try_get::<_, i64>(0)?)
                        .map_err(|_| StorageError::Catalogue)?,
                    source: r.try_get::<_, Json<Value>>(1)?.0,
                    facts: r.try_get::<_, Json<DeliveryFacts>>(2)?.0,
                })
            })
            .transpose()?;
        let choices = selection
            .or_else(|| latest.as_ref().map(|a| &a.source["selection"]))
            .unwrap_or(&Value::Null);
        // Timestamps serialized by jsonb must compare across pooled sessions.
        read.batch_execute("SET LOCAL ROLE labelkit_app; SET LOCAL TIME ZONE 'UTC'")?;
        check_role(&mut read)?;
        let row = read
            .query_opt(include_str!("catalogue.sql"), &[&release, &Json(choices)])?
            .ok_or(StorageError::Catalogue)?;
        // Restore the private queue role without resetting to a session owner.
        read.rollback()?;
        let tenant: String = row.try_get(1)?;
        let release: String = row.try_get(2)?;
        Ok(Self {
            actor: row.try_get(0)?,
            tenant,
            release,
            source: row.try_get::<_, Json<Value>>(3)?.0,
            latest,
        })
    }

    fn approval_version(&self, facts: &DeliveryFacts) -> Result<u32, StorageError> {
        if let Some(a) = &self.latest
            && a.actor == self.actor
            && a.source == self.source
            && &a.facts == facts
        {
            return Ok(a.version);
        }
        self.latest
            .as_ref()
            .map_or(0, |a| a.version)
            .checked_add(1)
            .ok_or(StorageError::Catalogue)
    }

    /// The same release lock guards first approval and first enqueue.
    pub fn approve(
        &self,
        mut tx: Transaction<'_>,
        facts: &DeliveryFacts,
    ) -> Result<u32, StorageError> {
        DurableQueue::lock_release(&mut tx, &self.tenant, &self.release)?;
        if Self::read(&mut tx, &self.release, Some(&self.source["selection"]))? != *self {
            return Err(StorageError::Catalogue);
        }
        facts.complete(self.source.clone(), &self.tenant)?;
        let version = self.approval_version(facts)?;
        if self.latest.as_ref().is_some_and(|a| a.version == version) {
            tx.commit()?;
            return Ok(version);
        }
        tx.execute(
            "INSERT INTO delivery.versions (tenant,release,version,source,facts,approved_by)
             VALUES ($1::text::uuid,$2::text::uuid,$3,$4,$5,$6::text::uuid)",
            &[
                &self.tenant,
                &self.release,
                &i64::from(version),
                &Json(&self.source),
                &Json(facts),
                &self.actor,
            ],
        )?;
        let verified = CatalogueRelease::load(&mut tx, &self.release)?;
        if verified.actor != self.actor
            || verified.version != version
            || verified.source != self.source
            || &verified.facts != facts
        {
            return Err(StorageError::Catalogue);
        }
        tx.commit()?;
        Ok(version)
    }
}

#[derive(PartialEq)]
pub struct CatalogueRelease {
    actor: String,
    tenant: String,
    release: String,
    version: u32,
    source: Value,
    facts: DeliveryFacts,
}

impl CatalogueRelease {
    /// Read-only review of the exact approved inputs. Keep the opaque
    /// release server-side for the subsequent comparison under lock.
    pub fn review(&self) -> (u32, &Value, &DeliveryFacts) {
        (self.version, &self.source, &self.facts)
    }

    pub fn load(tx: &mut Transaction<'_>, release: &str) -> Result<Self, StorageError> {
        let draft = CatalogueDraft::load(tx, release)?;
        let approved = draft
            .latest
            .filter(|a| a.source == draft.source)
            .ok_or(StorageError::Catalogue)?;
        let result = Self {
            actor: draft.actor,
            tenant: draft.tenant,
            release: draft.release,
            version: approved.version,
            source: draft.source,
            facts: approved.facts,
        };
        result.parse()?;
        Ok(result)
    }

    fn parse(&self) -> Result<ern::Snapshot, StorageError> {
        self.facts.complete(self.source.clone(), &self.tenant)
    }

    /// Consumes a dedicated, freshly scoped transaction. Any failure rolls
    /// back the insert. The final statement snapshot is the authorization
    /// point, after all queue lock waits, including the actual insert.
    pub fn enqueue_test(
        &self,
        tx: Transaction<'_>,
        header: &ern::Header<'_>,
        stores: Vec<StoreId>,
        now: SystemTime,
    ) -> Result<JobId, StorageError> {
        self.enqueue_checked(tx, header, now, |_| Ok((Action::NewRelease, stores)))
    }

    fn enqueue_checked(
        &self,
        mut tx: Transaction<'_>,
        header: &ern::Header<'_>,
        now: SystemTime,
        targets: impl FnOnce(&crate::Queue<()>) -> Result<(Action, Vec<StoreId>), StorageError>,
    ) -> Result<JobId, StorageError> {
        let mut history = DurableQueue::history(&mut tx, &self.tenant, &self.release)?;
        if Self::load(&mut tx, &self.release)? != *self {
            return Err(StorageError::Catalogue);
        }
        let (action, stores) = targets(&history)?;
        let audit = Json(serde_json::json!({"action":action,"stores":stores}));
        let delivery = Delivery {
            tenant_id: self.tenant.clone(),
            release_id: self.release.clone(),
            version: self.version,
            action,
            stores,
            ern_xml: self.parse()?.generate(&self.tenant, header)?,
            assets: crate::media::assets(&self.source)?,
        };
        let id = DurableQueue::insert(&mut tx, &mut history, delivery, now)?;
        // Match withAudit: write as the pinned user in the job transaction.
        // Restore the worker role before the final authorization check.
        let worker: String = tx.query_one("SELECT current_user::text", &[])?.try_get(0)?;
        tx.batch_execute("SET LOCAL ROLE labelkit_app")?;
        let written = tx.execute(
            "INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action,after)
             VALUES (gen_random_uuid(),$1::text::uuid,$2,'user','release',$3,'ddex.test_enqueue',
                     jsonb_build_object('version',$4::bigint,'jobId',$5::text) || $6::jsonb)",
            &[&self.tenant,&self.actor,&self.release,&i64::from(self.version),&id.0.to_string(),&audit],
        )?;
        tx.query_one("SELECT set_config('role',$1,true)", &[&worker])?;
        if written != 1 || Self::load(&mut tx, &self.release)? != *self {
            return Err(StorageError::Catalogue);
        }
        tx.commit()?;
        Ok(id)
    }
}

#[cfg(feature = "test-host")]
#[path = "owner_page.rs"]
pub(crate) mod owner_page;
