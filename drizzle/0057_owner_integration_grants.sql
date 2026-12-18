SET LOCAL lock_timeout = '5s';
--> statement-breakpoint
-- Drain old RLS statements before touching api_keys. Otherwise a legacy statement can
-- load the old predicate, wait behind our ALTER and then use that predicate after commit.
-- Block the protected relations before planning, including reads of existing receipts.
LOCK TABLE api_create_requests, releases, release_tracks, recordings, parties IN ACCESS EXCLUSIVE MODE;
--> statement-breakpoint
ALTER TABLE "api_keys" DROP CONSTRAINT "api_keys_scopes_allowed";--> statement-breakpoint
ALTER TABLE "api_keys" ADD CONSTRAINT "api_keys_scopes_allowed" CHECK ("api_keys"."scopes" <@ ARRAY['catalog:read','catalog:write','processing:request','integration:create']::text[] AND cardinality("api_keys"."scopes") > 0) NOT VALID;
--> statement-breakpoint
-- Existing keys keep their historical scopes. Only the new issuance path can grant creates.
CREATE FUNCTION app.create_api_key(
	new_key uuid, target_org uuid, key_name text, key_prefix text, key_hash text, key_scopes text[], trusted_integration boolean
) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
	uid uuid := app.current_user_id();
	actor uuid := gen_random_uuid();
	clean_name text := btrim(key_name);
BEGIN
	IF uid IS NULL OR NOT app.has_role(target_org, ARRAY['owner']) THEN
		RAISE EXCEPTION 'only an owner can create API keys' USING ERRCODE = '42501';
	END IF;
	-- Only a newly issued credential can carry this marker. Never accept it from a caller.
	IF 'integration:create' = ANY(key_scopes) OR
	   trusted_integration IS DISTINCT FROM ('catalog:write' = ANY(key_scopes)) OR
	   (trusted_integration AND 'processing:request' = ANY(key_scopes)) THEN
		RAISE EXCEPTION 'invalid integration grant' USING ERRCODE = '42501';
	END IF;
	IF trusted_integration THEN
		key_scopes := array_replace(key_scopes, 'catalog:write', 'integration:create');
	END IF;
	-- A brake on abuse, and on keys nobody remembers: at most 10 live keys per label.
	IF (SELECT count(*) FROM api_keys WHERE org_id = target_org AND revoked_at IS NULL) >= 10 THEN
		RAISE EXCEPTION 'API key limit reached' USING ERRCODE = '54000';
	END IF;
	INSERT INTO memberships (org_id, user_id, role, onboarded_at) VALUES (target_org, actor, 'agent', now());
	INSERT INTO api_keys (id, org_id, actor_id, name, prefix, key_sha256, scopes, created_by)
	VALUES (new_key, target_org, actor, clean_name, key_prefix, key_hash, key_scopes, uid);
	INSERT INTO audit_log (id, org_id, actor_id, actor_kind, entity, entity_id, action, after)
	VALUES (
		gen_random_uuid(), target_org, uid::text, 'user', 'api_key', new_key::text, 'api_key_create',
		jsonb_build_object('name', clean_name, 'prefix', key_prefix, 'scopes', to_jsonb(key_scopes))
	);
	RETURN actor;
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.create_api_key(uuid, uuid, text, text, text, text[], boolean) FROM PUBLIC;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.create_api_key(uuid, uuid, text, text, text, text[], boolean) TO labelkit_app;--> statement-breakpoint


-- Keep prior versions able to issue read keys. Old write requests fail closed.
CREATE OR REPLACE FUNCTION app.create_api_key(
	new_key uuid, target_org uuid, key_name text, key_prefix text, key_hash text, key_scopes text[]
) RETURNS uuid LANGUAGE sql SECURITY INVOKER SET search_path = pg_catalog AS $$
	SELECT app.create_api_key(new_key, target_org, key_name, key_prefix, key_hash, key_scopes, false)
$$;
--> statement-breakpoint
CREATE OR REPLACE FUNCTION app.can_catalog_create(target_org uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
 SELECT app.has_role(target_org, ARRAY['agent']) AND EXISTS (
  SELECT 1 FROM api_keys WHERE org_id = target_org AND actor_id = app.current_user_id()
  AND revoked_at IS NULL AND 'integration:create' = ANY(scopes)
 ) AND EXISTS (SELECT 1 FROM orgs WHERE id = target_org AND closed_at IS NULL)
$$;
--> statement-breakpoint
-- Serialize the request (including receipt lookup) with owner revocation.
CREATE FUNCTION app.lock_catalog_grant(target_org uuid, target_key uuid, target_actor uuid)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
	PERFORM 1 FROM public.api_keys
	WHERE id = target_key AND org_id = target_org AND actor_id = target_actor
	AND target_actor = app.current_user_id() AND revoked_at IS NULL
	AND 'integration:create' = ANY(scopes) FOR SHARE;
	RETURN FOUND AND app.can_catalog_create(target_org);
END
$$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.lock_catalog_grant(uuid, uuid, uuid) FROM PUBLIC;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.lock_catalog_grant(uuid, uuid, uuid) TO labelkit_app;
