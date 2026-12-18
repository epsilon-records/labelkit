SET LOCAL lock_timeout = '5s';--> statement-breakpoint
ALTER TABLE "api_keys" DROP CONSTRAINT "api_keys_scopes_allowed";--> statement-breakpoint
ALTER TABLE "api_keys" ADD CONSTRAINT "api_keys_scopes_allowed" CHECK ("api_keys"."scopes" <@ ARRAY['catalog:read','catalog:write','processing:request','integration:create']::text[] AND cardinality("api_keys"."scopes") > 0 OR "api_keys"."scopes" = ARRAY['webhooks:manage']::text[]) NOT VALID;--> statement-breakpoint
-- The existing owner-only, audited issuer accepts the new singleton scope.
CREATE SCHEMA outbound;
--> statement-breakpoint
REVOKE ALL ON SCHEMA outbound FROM PUBLIC, anon, authenticated, service_role;
--> statement-breakpoint
GRANT USAGE ON SCHEMA outbound TO labelkit_app;
--> statement-breakpoint
CREATE TABLE outbound.subscriptions (
 id uuid PRIMARY KEY,
 org_id uuid NOT NULL REFERENCES public.orgs(id) ON DELETE CASCADE,
 actor_id uuid NOT NULL DEFAULT app.current_user_id(),
 endpoint text NOT NULL CHECK (endpoint LIKE 'https://%' AND length(endpoint) <= 2048),
 events text[] NOT NULL CHECK (cardinality(events) BETWEEN 1 AND 8 AND events <@ ARRAY[
 'release.created','release.updated','track.created','track.updated',
 'recording.created','recording.updated','artist.created','artist.updated']),
 sealed_secret text NOT NULL,
 revision uuid NOT NULL DEFAULT gen_random_uuid(),
 enabled boolean NOT NULL DEFAULT true,
 UNIQUE(org_id,id)
);
--> statement-breakpoint
CREATE TABLE outbound.deliveries (
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
 org_id uuid NOT NULL,
 subscription_id uuid NOT NULL,
 revision uuid NOT NULL,
 body text NOT NULL,
 created_at timestamptz NOT NULL DEFAULT now(),
 due_at timestamptz NOT NULL DEFAULT now(),
 attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
 state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','sending','sent','failed','cancelled')),
 lease uuid,
 status_code integer,
 FOREIGN KEY(org_id,subscription_id) REFERENCES outbound.subscriptions(org_id,id) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX outbound_due ON outbound.deliveries(due_at) WHERE state IN ('pending','sending');
--> statement-breakpoint
CREATE INDEX outbound_history ON outbound.deliveries(org_id,subscription_id,created_at);
--> statement-breakpoint
ALTER TABLE outbound.subscriptions ENABLE ROW LEVEL SECURITY;
--> statement-breakpoint
ALTER TABLE outbound.deliveries ENABLE ROW LEVEL SECURITY;
--> statement-breakpoint
REVOKE ALL ON ALL TABLES IN SCHEMA outbound FROM PUBLIC, anon, authenticated, service_role, labelkit_app;
--> statement-breakpoint
CREATE FUNCTION outbound.authorized(target uuid, creator uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (SELECT FROM public.orgs WHERE id=target AND closed_at IS NULL)
 AND (app.has_role(target,ARRAY['owner']) OR
 (creator=app.current_user_id() AND app.has_role(target,ARRAY['agent']) AND EXISTS (
 SELECT FROM public.api_keys WHERE org_id=target AND actor_id=creator AND revoked_at IS NULL
 AND scopes=ARRAY['webhooks:manage'])))
$$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.authorized(uuid,uuid) FROM PUBLIC;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION outbound.authorized(uuid,uuid) TO labelkit_app;
--> statement-breakpoint
CREATE POLICY subscription_access ON outbound.subscriptions TO labelkit_app
 USING (outbound.authorized(org_id,actor_id)) WITH CHECK (outbound.authorized(org_id,actor_id));
--> statement-breakpoint
GRANT SELECT(id,org_id,endpoint,events,enabled), INSERT(id,org_id,endpoint,events,sealed_secret),
 UPDATE(endpoint,events,sealed_secret,enabled,revision) ON outbound.subscriptions TO labelkit_app;
--> statement-breakpoint
CREATE POLICY delivery_history ON outbound.deliveries FOR SELECT TO labelkit_app
 USING (app.has_role(org_id,ARRAY['owner']));
--> statement-breakpoint
GRANT SELECT(id,org_id,subscription_id,created_at,attempts,state,status_code) ON outbound.deliveries TO labelkit_app;
--> statement-breakpoint
-- Never copy a URL or signing material to the audit log.
CREATE FUNCTION outbound.audit_subscription() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE operation text;
BEGIN
 IF TG_OP='INSERT' THEN operation := 'create';
 ELSIF NOT NEW.enabled THEN operation := 'disable';
 ELSIF NEW.sealed_secret IS DISTINCT FROM OLD.sealed_secret THEN operation := 'rotate';
 ELSE operation := 'update';
 END IF;
 INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action)
 VALUES(gen_random_uuid(),NEW.org_id,app.current_user_id()::text,
 CASE WHEN app.has_role(NEW.org_id,ARRAY['owner']) THEN 'user' ELSE 'agent' END::public.actor_kind,
 'webhook',NEW.id::text,'webhook_'||operation);
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.audit_subscription() FROM PUBLIC;
--> statement-breakpoint
CREATE TRIGGER audit_subscription AFTER INSERT OR UPDATE ON outbound.subscriptions
 FOR EACH ROW EXECUTE FUNCTION outbound.audit_subscription();
--> statement-breakpoint
-- Serialize new subscriptions with revocation so none can be orphaned.
CREATE FUNCTION outbound.lock_grant() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN
 IF NOT app.has_role(NEW.org_id,ARRAY['owner']) THEN
  PERFORM FROM public.api_keys WHERE actor_id=app.current_user_id() AND org_id=NEW.org_id
    AND scopes=ARRAY['webhooks:manage'] AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RAISE insufficient_privilege; END IF;
 END IF;
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.lock_grant() FROM PUBLIC;
--> statement-breakpoint
CREATE TRIGGER lock_grant BEFORE INSERT ON outbound.subscriptions
 FOR EACH ROW EXECUTE FUNCTION outbound.lock_grant();
--> statement-breakpoint
CREATE FUNCTION outbound.revoke_subscriptions() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN
 UPDATE outbound.subscriptions SET enabled=false,revision=gen_random_uuid()
 WHERE org_id=NEW.org_id AND actor_id=NEW.actor_id AND enabled;
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.revoke_subscriptions() FROM PUBLIC;
--> statement-breakpoint
CREATE TRIGGER revoke_subscriptions AFTER UPDATE OF revoked_at ON public.api_keys
 FOR EACH ROW WHEN (NEW.revoked_at IS NOT NULL AND NEW.scopes=ARRAY['webhooks:manage'])
 EXECUTE FUNCTION outbound.revoke_subscriptions();
