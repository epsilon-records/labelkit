-- EPSILON-526. No provider credentials or worker login are installed by this migration.
CREATE SCHEMA sender_ops;
--> statement-breakpoint
REVOKE ALL ON SCHEMA sender_ops FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_auth_email;
--> statement-breakpoint
DO $$ BEGIN
 IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='labelkit_sender_worker') THEN
  CREATE ROLE labelkit_sender_worker NOLOGIN NOINHERIT NOBYPASSRLS;
 END IF;
END $$;
--> statement-breakpoint
GRANT labelkit_sender_worker TO postgres;
--> statement-breakpoint
GRANT USAGE ON SCHEMA sender_ops TO labelkit_sender_worker;
--> statement-breakpoint
CREATE TABLE sender_ops.settings (
 org_id uuid PRIMARY KEY REFERENCES public.orgs(id) ON DELETE CASCADE,
 revision uuid NOT NULL DEFAULT gen_random_uuid(),
 requested_by uuid, pending text, challenge uuid, expires timestamptz,
 phase text NOT NULL DEFAULT 'idle' CHECK (phase IN ('idle','proof','queued','dns','retry','blocked')),
 records jsonb NOT NULL DEFAULT '[]',
 active_key uuid,
 last_request timestamptz
);
--> statement-breakpoint
-- Only domains created by this worker may be reused. Never adopt another account resource by name.
CREATE TABLE sender_ops.domains (
 domain text PRIMARY KEY, provider_id uuid NOT NULL UNIQUE
);
--> statement-breakpoint
-- Commit an issuance intent BEFORE the remote call. Keep unknown outcomes for reconciliation.
CREATE TABLE sender_ops.keys (
 attempt uuid PRIMARY KEY DEFAULT gen_random_uuid(),
 org_id uuid NOT NULL, revision uuid NOT NULL, domain text NOT NULL,
 provider_id uuid UNIQUE,
 state text NOT NULL DEFAULT 'issuing' CHECK (state IN ('issuing','active','retired')),
 created_at timestamptz NOT NULL DEFAULT now()
);
--> statement-breakpoint
CREATE UNIQUE INDEX sender_active_key ON sender_ops.keys(org_id) WHERE state='active';
--> statement-breakpoint
ALTER TABLE sender_ops.settings ENABLE ROW LEVEL SECURITY;
--> statement-breakpoint
ALTER TABLE sender_ops.domains ENABLE ROW LEVEL SECURITY;
--> statement-breakpoint
ALTER TABLE sender_ops.keys ENABLE ROW LEVEL SECURITY;
--> statement-breakpoint
REVOKE ALL ON ALL TABLES IN SCHEMA sender_ops FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_auth_email;
--> statement-breakpoint
GRANT SELECT ON sender_ops.settings, sender_ops.domains, sender_ops.keys TO labelkit_sender_worker;
--> statement-breakpoint
GRANT INSERT ON sender_ops.domains TO labelkit_sender_worker;
--> statement-breakpoint
CREATE POLICY worker_read ON sender_ops.settings FOR SELECT TO labelkit_sender_worker USING (true);
--> statement-breakpoint
CREATE POLICY worker_domains ON sender_ops.domains TO labelkit_sender_worker USING (true) WITH CHECK (true);
--> statement-breakpoint
CREATE POLICY worker_read ON sender_ops.keys FOR SELECT TO labelkit_sender_worker USING (true);
--> statement-breakpoint
-- Retire on owner removal of a sender, replacement or cascading tenant purge.
CREATE FUNCTION sender_ops.retire_key() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
BEGIN
 UPDATE sender_ops.keys SET state='retired' WHERE org_id=OLD.org_id AND state='active';
 RETURN OLD;
END $$;
--> statement-breakpoint
CREATE TRIGGER retire_sender AFTER DELETE ON sender_ops.settings
 FOR EACH ROW EXECUTE FUNCTION sender_ops.retire_key();
--> statement-breakpoint
CREATE FUNCTION app.sender_settings(target uuid) RETURNS jsonb
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
 SELECT jsonb_build_object('revision',s.revision,'active',a.domain,'managed',s.active_key IS NOT NULL,
  'pending',s.pending,'challenge',s.challenge,'phase',coalesce(s.phase,'idle'),
  'expired',coalesce(s.expires <= now(),false),'records',coalesce(s.records,'[]'::jsonb))
 FROM public.orgs o LEFT JOIN sender_ops.settings s ON o.id=s.org_id
 LEFT JOIN public.org_auth_senders a ON o.id=a.org_id
 WHERE o.id=target AND o.closed_at IS NULL AND app.has_role(target,ARRAY['owner'])
$$;
--> statement-breakpoint
CREATE FUNCTION app.change_sender(target uuid, seen uuid, op text, hostname text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
 s sender_ops.settings;
 uid uuid := app.current_user_id();
 old_domain text;
BEGIN
 IF NOT app.has_role(target,ARRAY['owner']) THEN RETURN false; END IF;
 PERFORM 1 FROM public.orgs WHERE id=target AND closed_at IS NULL FOR UPDATE;
 IF NOT FOUND THEN RETURN false; END IF;
 PERFORM 1 FROM public.memberships WHERE org_id=target AND user_id=uid AND role='owner' FOR SHARE;
 IF NOT FOUND THEN RETURN false; END IF;
 SELECT * INTO s FROM sender_ops.settings WHERE org_id=target FOR UPDATE;
 IF seen IS DISTINCT FROM s.revision THEN RETURN false; END IF;
 SELECT domain INTO old_domain FROM public.org_auth_senders WHERE org_id=target;
 IF old_domain IS NOT NULL AND s.active_key IS NULL THEN RETURN false; END IF;
 IF op='start' THEN
  IF hostname IS NULL OR length(hostname)>253 OR hostname !~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'
   OR hostname ~ '(^|\.)(labelkit\.co|netlify\.app|supabase\.co)$'
   OR s.last_request > now()-interval '30 seconds' THEN RETURN false; END IF;
  INSERT INTO sender_ops.settings(org_id) VALUES(target) ON CONFLICT DO NOTHING;
  UPDATE sender_ops.settings SET pending=hostname, requested_by=uid, challenge=gen_random_uuid(),
   expires=now()+interval '48 hours', phase='proof', records='[]', revision=gen_random_uuid(), last_request=now()
   WHERE org_id=target;
 ELSIF op='check' AND s.phase IN ('proof','dns','retry') AND s.expires>now() THEN
  UPDATE sender_ops.settings SET phase='queued', requested_by=uid, revision=gen_random_uuid() WHERE org_id=target;
 ELSIF (op='cancel' AND s.pending IS NOT NULL) OR (op='remove' AND s.active_key IS NOT NULL) THEN
  IF op='remove' THEN
   DELETE FROM public.org_auth_senders WHERE org_id=target;
   UPDATE sender_ops.keys SET state='retired' WHERE attempt=s.active_key;
   UPDATE sender_ops.settings SET active_key=NULL WHERE org_id=target;
  END IF;
  UPDATE sender_ops.settings SET pending=NULL, requested_by=NULL, challenge=NULL, expires=NULL,
   phase='idle', records='[]', revision=gen_random_uuid() WHERE org_id=target;
 ELSE RETURN false;
 END IF;
 INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action,after)
 VALUES(gen_random_uuid(),target,uid::text,'user','auth_sender',target::text,'sender_'||op,
 jsonb_build_object('domain',CASE WHEN op='start' THEN hostname WHEN op='remove' THEN old_domain ELSE s.pending END));
 RETURN true;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.sender_settings(uuid), app.change_sender(uuid,uuid,text,text)
 FROM PUBLIC,anon,authenticated,service_role,labelkit_auth_email;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.sender_settings(uuid), app.change_sender(uuid,uuid,text,text) TO labelkit_app;
--> statement-breakpoint
-- All worker transitions compare the owner's revision. Reserve and publish also lock the
-- requesting owner's membership, the open label and the domain across concurrent claims.
CREATE FUNCTION sender_ops.advance(target uuid, seen uuid, step text, dns jsonb DEFAULT '[]',
 intent uuid DEFAULT NULL, remote_id uuid DEFAULT NULL, sealed text DEFAULT NULL) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE s sender_ops.settings; result uuid := gen_random_uuid(); label_open boolean;
BEGIN
 -- A closed label must leave the bounded queue even during the restore grace period.
 SELECT closed_at IS NULL INTO label_open FROM public.orgs WHERE id=target FOR UPDATE;
 IF NOT FOUND THEN RETURN NULL; END IF;
 SELECT * INTO s FROM sender_ops.settings WHERE org_id=target AND revision=seen AND phase='queued' FOR UPDATE;
 IF NOT FOUND THEN RETURN NULL; END IF;
 PERFORM 1 FROM public.memberships WHERE org_id=target AND user_id=s.requested_by AND role='owner' FOR SHARE;
 IF NOT FOUND OR NOT label_open OR s.expires<=clock_timestamp() THEN step:='blocked'; END IF;
 IF step IN ('preflight','reserve','publish') THEN
  PERFORM pg_advisory_xact_lock(hashtextextended(s.pending,526));
  IF EXISTS(SELECT FROM public.org_auth_senders WHERE domain=s.pending AND org_id<>target)
    OR EXISTS(SELECT FROM sender_ops.keys WHERE domain=s.pending AND org_id<>target)
    OR EXISTS(SELECT FROM public.org_auth_senders WHERE org_id=target AND s.active_key IS NULL) THEN
   step:='blocked';
  END IF;
 END IF;
 -- Never issue another key while an earlier outcome for this label is unknown.
 IF step IN ('preflight','reserve') AND EXISTS(
  SELECT FROM sender_ops.keys WHERE org_id=target AND state='issuing'
 ) THEN step:='blocked'; END IF;
 IF step='preflight' THEN RETURN seen; END IF;
 IF step='reserve' THEN
  INSERT INTO sender_ops.keys(org_id,revision,domain) VALUES(target,seen,s.pending) RETURNING attempt INTO result;
  RETURN result;
 ELSIF step='publish' THEN
  IF remote_id IS NULL OR sealed IS NULL OR sealed NOT LIKE 'v1.%' OR NOT EXISTS(
   SELECT FROM sender_ops.keys WHERE attempt=intent AND org_id=target AND revision=seen
    AND domain=s.pending AND state='issuing' AND provider_id=remote_id FOR UPDATE) THEN RETURN NULL; END IF;
  INSERT INTO public.org_auth_senders(org_id,domain,resend_key_sealed)
   VALUES(target,s.pending,sealed) ON CONFLICT(org_id) DO UPDATE SET
   domain=excluded.domain,resend_key_sealed=excluded.resend_key_sealed,created_at=now();
  UPDATE sender_ops.keys SET state='retired' WHERE attempt=s.active_key;
  UPDATE sender_ops.keys SET state='active',provider_id=remote_id WHERE attempt=intent;
  UPDATE sender_ops.settings SET active_key=intent,revision=result,phase='idle',pending=NULL,
   challenge=NULL,records='[]',expires=NULL,requested_by=NULL WHERE org_id=target;
 ELSIF step IN ('dns','retry','blocked') THEN
  UPDATE sender_ops.settings SET revision=result, phase=step, records=dns WHERE org_id=target;
 ELSE RETURN NULL;
 END IF;
 INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action,after)
 VALUES(gen_random_uuid(),target,'sender-worker','system','auth_sender',target::text,'sender_'||step,
 jsonb_build_object('domain',s.pending,'requestedBy',s.requested_by));
 RETURN CASE WHEN step='blocked' THEN NULL ELSE result END;
END $$;
--> statement-breakpoint
-- Remember the id even if the owner cancelled during the remote call. Only a
-- lost creation response then needs name-based recovery.
CREATE FUNCTION sender_ops.issued(intent uuid, remote_id uuid) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = '' AS $$
 UPDATE sender_ops.keys SET provider_id=remote_id
 WHERE attempt=intent AND state='issuing' AND provider_id IS NULL
$$;
--> statement-breakpoint
CREATE FUNCTION sender_ops.cleaned(intent uuid) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE target uuid;
BEGIN
 DELETE FROM sender_ops.keys WHERE attempt=intent AND state<>'active' RETURNING org_id INTO target;
 IF FOUND AND EXISTS(SELECT FROM public.orgs WHERE id=target) THEN
  INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action)
  VALUES(gen_random_uuid(),target,'sender-worker','system','auth_sender',target::text,'sender_revoked');
 END IF;
END $$;
--> statement-breakpoint
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA sender_ops FROM PUBLIC,anon,authenticated,service_role,labelkit_app,labelkit_auth_email;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION sender_ops.advance(uuid,uuid,text,jsonb,uuid,uuid,text),sender_ops.issued(uuid,uuid),sender_ops.cleaned(uuid)
 TO labelkit_sender_worker;
