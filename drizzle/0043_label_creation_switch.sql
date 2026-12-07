-- Label creation switch (labelkit#291): whether a signed-in account may create a label is a row in the
-- database, read by app.create_org and by /signup/label, so it can be opened or closed without a
-- build or a deploy. It starts closed. To open it (the database owner, in the SQL editor):
--
--   UPDATE app.settings SET enabled = true, updated_at = now() WHERE key = 'label_creation';
--
-- and `enabled = false` to close it again. A missing row also counts as closed.
--
-- The table holds named on/off switches, one row each; only the database owner reads or writes it.
-- The app role reads a switch through app.label_creation_open(), never the table itself.
CREATE TABLE app.settings (
	key text PRIMARY KEY CHECK (key IN ('label_creation')),
	enabled boolean NOT NULL DEFAULT false,
	updated_at timestamptz NOT NULL DEFAULT now()
);--> statement-breakpoint
ALTER TABLE app.settings ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
REVOKE ALL ON TABLE app.settings FROM PUBLIC, anon, authenticated, service_role, labelkit_app;--> statement-breakpoint
INSERT INTO app.settings (key, enabled) VALUES ('label_creation', false);--> statement-breakpoint

CREATE FUNCTION app.label_creation_open() RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
	SELECT coalesce((SELECT s.enabled FROM app.settings s WHERE s.key = 'label_creation'), false)
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.label_creation_open() FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.label_creation_open() TO labelkit_app;--> statement-breakpoint

-- app.create_org as in 0023, plus one check: it refuses while label creation is closed. CREATE OR
-- REPLACE keeps the function's grants.
CREATE OR REPLACE FUNCTION app.create_org(new_org uuid, org_name text, org_slug text) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = public AS $$
DECLARE
	uid uuid := app.current_user_id();
	clean_name text := btrim(org_name);
BEGIN
	IF uid IS NULL THEN
		RAISE EXCEPTION 'create_org needs a signed-in user' USING ERRCODE = '42501';
	END IF;
	IF NOT app.label_creation_open() THEN
		RAISE EXCEPTION 'label creation is closed' USING ERRCODE = '55000';
	END IF;
	IF clean_name IS NULL OR length(clean_name) NOT BETWEEN 1 AND 120 THEN
		RAISE EXCEPTION 'invalid label name' USING ERRCODE = '22023';
	END IF;
	IF org_slug IS NULL OR org_slug !~ '^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$' THEN
		RAISE EXCEPTION 'invalid label slug' USING ERRCODE = '22023';
	END IF;
	-- A brake on abuse: an account may own at most three labels.
	IF (SELECT count(*) FROM memberships WHERE user_id = uid AND role = 'owner') >= 3 THEN
		RAISE EXCEPTION 'label limit reached' USING ERRCODE = '54000';
	END IF;
	INSERT INTO orgs (id, name, slug) VALUES (new_org, clean_name, org_slug);
	INSERT INTO memberships (org_id, user_id, role) VALUES (new_org, uid, 'owner');
	INSERT INTO audit_log (id, org_id, actor_id, actor_kind, entity, entity_id, action, after)
	VALUES (
		gen_random_uuid(), new_org, uid::text, 'user', 'org', new_org::text, 'create_org',
		jsonb_build_object('name', clean_name, 'slug', org_slug)
	);
END
$$;
