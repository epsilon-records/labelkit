-- A withdrawal can cancel a job before its first POST.
ALTER TABLE audiokit_jobs DROP CONSTRAINT audiokit_jobs_submitted_complete,
 ADD CONSTRAINT audiokit_jobs_submitted_complete CHECK (status IN ('queued','failed','canceled')
 OR (provider_job_id IS NOT NULL AND submitted_at IS NOT NULL));
--> statement-breakpoint
-- Preserve grant history. A new grant gets a new identity.
REVOKE DELETE, UPDATE ON consents FROM labelkit_app;
GRANT UPDATE (revoked_at) ON consents TO labelkit_app;
REVOKE UPDATE (operation, authorization_id) ON audiokit_jobs FROM labelkit_app;
--> statement-breakpoint
CREATE FUNCTION app.signed_consent_agreement(tenant uuid, artist uuid, agreement uuid)
RETURNS boolean LANGUAGE sql SET search_path = pg_catalog, public AS $$
 SELECT EXISTS (SELECT FROM agreements a
 WHERE a.org_id = tenant AND a.counterparty_id = artist AND a.id = agreement
 AND a.status = 'active' AND a.signed_on <= current_date AND a.territory = 'WW'
 AND (a.starts_on IS NULL OR a.starts_on <= current_date)
 AND (a.ends_on IS NULL OR a.ends_on >= current_date))
$$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.signed_consent_agreement(uuid,uuid,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION app.signed_consent_agreement(uuid,uuid,uuid) TO labelkit_app;
--> statement-breakpoint
CREATE FUNCTION app.validate_consent() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
 IF TG_OP = 'UPDATE' AND OLD.revoked_at IS NOT NULL THEN
  RAISE EXCEPTION 'a withdrawn consent cannot be restored';
 END IF;
 IF NEW.revoked_at IS NULL AND NEW.purpose IN ('voice','generation')
 AND NOT app.signed_consent_agreement(NEW.org_id, NEW.party_id, NEW.agreement_id) THEN
  RAISE EXCEPTION 'signed artist agreement required';
 END IF;
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.validate_consent() FROM PUBLIC;
CREATE TRIGGER validate_consent BEFORE INSERT OR UPDATE ON consents
 FOR EACH ROW EXECUTE FUNCTION app.validate_consent();
--> statement-breakpoint
-- Called by authorize under its existing membership check, and by the worker.
-- Lock matching grants until queue/dispatch commits. Withdrawal locks the same
-- rows before it cancels jobs, so it sees any submission that won the race.
CREATE FUNCTION app.processing_basis(target_org uuid, target_recording uuid, wanted processing_purpose)
RETURNS jsonb LANGUAGE plpgsql SET search_path = pg_catalog, public AS $$
DECLARE
 artists uuid[];
 grants uuid[];
 consenting uuid[];
 controlled numeric;
BEGIN
 SELECT array_agg(DISTINCT party_id ORDER BY party_id) INTO artists FROM credits
 WHERE org_id = target_org AND recording_id = target_recording AND role = 'main';
 SELECT array_agg(k.id ORDER BY k.id), array_agg(k.party_id) INTO grants, consenting FROM (
  SELECT c.id, c.party_id FROM consents c
  WHERE c.org_id = target_org AND c.party_id = ANY(artists) AND c.purpose = wanted
   AND (c.recording_id IS NULL OR c.recording_id = target_recording)
   AND c.revoked_at IS NULL AND c.granted_on <= current_date
   AND (c.expires_on IS NULL OR c.expires_on >= current_date)
   AND (wanted NOT IN ('voice','generation') OR
    app.signed_consent_agreement(c.org_id,c.party_id,c.agreement_id))
   AND NOT EXISTS (SELECT FROM consents withdrawn WHERE withdrawn.org_id = target_org
    AND withdrawn.party_id = c.party_id AND withdrawn.purpose = wanted
    AND (withdrawn.recording_id IS NULL OR withdrawn.recording_id = target_recording)
    AND withdrawn.revoked_at >= c.created_at)
  ORDER BY c.id FOR SHARE OF c
 ) k;
 SELECT sum(share) FILTER (WHERE holder_label_id IS NOT NULL) INTO controlled
 FROM rights_shares WHERE org_id = target_org AND recording_id = target_recording
 AND "right" = 'master' AND territory = 'WW';
 RETURN jsonb_build_object(
  'master_complete', EXISTS (SELECT FROM rights_shares WHERE org_id = target_org
    AND recording_id = target_recording AND "right" = 'master' AND territory = 'WW'),
  -- Full ownership is an independent basis (0010), never a way around withdrawal.
  'withdrawn', EXISTS (SELECT FROM consents w WHERE w.org_id = target_org
    AND w.purpose = wanted AND w.party_id = ANY(artists) AND w.revoked_at IS NOT NULL
    AND (w.recording_id IS NULL OR w.recording_id = target_recording)
    AND NOT (w.party_id = ANY(coalesce(consenting,'{}')))),
  'label_share', trim_scale(coalesce(controlled,0)),
  'consents', coalesce(grants,'{}'),
  'main_artists', coalesce(artists,'{}'),
  'missing_consent', ARRAY(SELECT unnest(artists) EXCEPT SELECT unnest(consenting) ORDER BY 1)
 );
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.processing_basis(uuid,uuid,processing_purpose) FROM PUBLIC;
--> statement-breakpoint
CREATE OR REPLACE FUNCTION app.authorize(target_org uuid, target_recording uuid, wanted processing_purpose)
 RETURNS authorization_decisions
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO pg_catalog, public
AS $function$
DECLARE
	caller_role text;
	facts jsonb;
	reasons text[] := ARRAY[]::text[];
	decision authorization_decisions;
BEGIN
	SELECT m.role::text INTO caller_role FROM memberships m
	WHERE m.org_id = target_org AND m.user_id = app.current_user_id()
		AND (app.pinned_org() IS NULL OR m.org_id = app.pinned_org());
	IF caller_role IS NULL OR caller_role NOT IN ('owner', 'catalog_manager', 'agent') THEN
		RAISE EXCEPTION 'not allowed to request processing' USING ERRCODE = '42501';
	END IF;
	IF NOT EXISTS (SELECT 1 FROM recordings WHERE id = target_recording AND org_id = target_org) THEN
		RAISE EXCEPTION 'recording not found' USING ERRCODE = 'P0002';
	END IF;

 facts := app.processing_basis(target_org,target_recording,wanted);
 IF NOT (facts->>'master_complete')::boolean THEN
  reasons := array_append(reasons,'master_incomplete');
 END IF;
 IF (facts->>'label_share')::numeric = 0 THEN
  reasons := array_append(reasons,'not_controlled');
 END IF;
 IF wanted IN ('stem_separation','mastering') THEN
  IF (facts->>'withdrawn')::boolean OR
     ((facts->>'label_share')::numeric < 100 AND facts->'consents' = '[]') THEN
   reasons := array_append(reasons,'consent_missing');
  END IF;
 ELSIF wanted IN ('voice','generation') THEN
  IF facts->'main_artists' = '[]' THEN
   reasons := array_append(reasons,'no_main_artist');
  ELSIF facts->'missing_consent' <> '[]' THEN
   reasons := array_append(reasons,'consent_missing');
  END IF;
 END IF;
 INSERT INTO authorization_decisions
  (id,org_id,recording_id,purpose,allowed,reasons,basis,actor_id,actor_kind)
 VALUES (gen_random_uuid(),target_org,target_recording,wanted,cardinality(reasons)=0,
  to_jsonb(reasons),facts,app.current_user_id()::text,
  CASE WHEN caller_role='agent' THEN 'agent'::actor_kind ELSE 'user'::actor_kind END)
 RETURNING * INTO decision;
 RETURN decision;
END $function$;
--> statement-breakpoint
-- A rights administrator can withdraw consent without general job write access.
CREATE FUNCTION app.cancel_withdrawn_jobs() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
 WITH canceled AS (
  UPDATE audiokit_jobs j SET status = 'canceled', finished_at = clock_timestamp(),
   error = jsonb_build_object('code','consent_withdrawn','cancelPending',j.provider_job_id IS NOT NULL)
  WHERE j.org_id = OLD.org_id AND j.status IN ('queued','submitted')
   AND (OLD.recording_id IS NULL OR j.recording_id = OLD.recording_id)
   AND (EXISTS (SELECT FROM authorization_decisions d
    WHERE d.org_id = j.org_id AND d.recording_id = j.recording_id AND d.id = j.authorization_id
     AND d.purpose = OLD.purpose
     AND (d.basis->'consents' ? OLD.id::text OR d.basis->'main_artists' ? OLD.party_id::text))
    OR (j.authorization_id IS NULL AND j.operation = 'stems' AND OLD.purpose = 'stem_separation'
     AND EXISTS (SELECT FROM credits c WHERE c.org_id = j.org_id AND c.recording_id = j.recording_id
      AND c.role = 'main' AND c.party_id = OLD.party_id)))
  RETURNING j.id,j.error
 )
 INSERT INTO audit_log (id,org_id,actor_id,actor_kind,entity,entity_id,action,after)
 SELECT gen_random_uuid(),OLD.org_id,'system:audiokit','system','audiokit_job',id::text,
  'consent_withdrawn',error || jsonb_build_object('consentId',OLD.id) FROM canceled;
 -- No voice operation or authoritative output-level release ledger exists yet.
 -- Never derive deletion authority from provider JSON, a vocals stem, a key
 -- prefix or the absence of a release track. Retain the affected ids for review.
 IF OLD.purpose IN ('voice','generation') THEN
  INSERT INTO audit_log (id,org_id,actor_id,actor_kind,entity,entity_id,action,after)
  SELECT gen_random_uuid(),OLD.org_id,'system:audiokit','system','audiokit_job',j.id::text,
   'voice_output_review',jsonb_build_object('consentId',OLD.id,'reason','unverified_release_or_provenance')
  FROM audiokit_jobs j JOIN authorization_decisions d
   ON d.org_id = j.org_id AND d.id = j.authorization_id AND d.recording_id = j.recording_id
  WHERE j.org_id = OLD.org_id AND d.purpose = OLD.purpose AND d.allowed
   AND d.basis->'consents' ? OLD.id::text AND j.provider_job_id IS NOT NULL;
 END IF;
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.cancel_withdrawn_jobs() FROM PUBLIC;
CREATE TRIGGER cancel_withdrawn_jobs AFTER UPDATE OF revoked_at ON consents
 FOR EACH ROW WHEN (OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL)
 EXECUTE FUNCTION app.cancel_withdrawn_jobs();

--> statement-breakpoint
-- Rolling upgrade interlock, not an authorization credential. Old workers do
-- not send a decision reference. Their UPDATE ... RETURNING must claim nothing.
-- Old webhooks and reconcilers must also leave withdrawn jobs terminal.
CREATE FUNCTION app.guard_consent_dispatch() RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
 IF OLD.operation = 'stems' AND OLD.status = 'queued' AND NEW.attempts > OLD.attempts
  AND current_setting('app.consent_dispatch',true) IS DISTINCT FROM OLD.id::text THEN
  RETURN NULL;
 END IF;
 IF OLD.status = 'canceled' AND OLD.error->>'code' IN ('consent_withdrawn','authorization_invalid')
  AND NEW.status <> OLD.status THEN
  RAISE EXCEPTION 'a withdrawn job cannot be reopened';
 END IF;
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.guard_consent_dispatch() FROM PUBLIC;
CREATE TRIGGER guard_consent_dispatch BEFORE UPDATE OF attempts,status ON audiokit_jobs
 FOR EACH ROW EXECUTE FUNCTION app.guard_consent_dispatch();
