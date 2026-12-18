-- Desktop catalogue IDs belong to the local SQLite catalogue, not public.releases.
-- Only the trusted upload service writes these rows, under the same pin as the web app.
CREATE TABLE app.desktop_uploads (
 org_id uuid NOT NULL REFERENCES public.orgs(id) ON DELETE CASCADE,
 id uuid NOT NULL,
 actor uuid NOT NULL,
 release_id uuid NOT NULL,
 owner_id uuid NOT NULL,
 format text NOT NULL CHECK (format IN ('WAV','JPEG','PNG')),
 bytes bigint NOT NULL CHECK (bytes BETWEEN 1 AND 4294967296),
 digest text NOT NULL CHECK (digest ~ '^[0-9a-f]{64}$'),
 upload_id text NOT NULL,
 status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','verifying','ready','rejected','cancelled','expired')),
 touched timestamptz NOT NULL DEFAULT now(),
 PRIMARY KEY (org_id,id)
);--> statement-breakpoint
CREATE INDEX desktop_open ON app.desktop_uploads(org_id,touched) WHERE status IN ('pending','verifying');--> statement-breakpoint
ALTER TABLE app.desktop_uploads ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
CREATE POLICY desktop_writers ON app.desktop_uploads TO labelkit_app
 USING (app.has_role(org_id, ARRAY['owner','catalog_manager']))
 WITH CHECK (app.has_role(org_id, ARRAY['owner','catalog_manager']));--> statement-breakpoint
GRANT SELECT, INSERT, UPDATE(status,touched) ON app.desktop_uploads TO labelkit_app;
