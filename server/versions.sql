-- Apply after the catalogue migrations and schema.sql. Private to the
-- trusted queue worker (SELECT, INSERT only). No public API or app grants.
CREATE TABLE delivery.versions (
    tenant uuid NOT NULL,
    release uuid NOT NULL,
    version bigint NOT NULL CHECK (version BETWEEN 1 AND 4294967295),
    source jsonb NOT NULL,
    facts jsonb NOT NULL,
    approved_by uuid NOT NULL,
    approved_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant, release, version),
    FOREIGN KEY (tenant, release) REFERENCES public.releases (org_id, id) ON DELETE CASCADE,
    CHECK (source->>'orgId' IS NOT DISTINCT FROM tenant::text),
    CHECK (source #>> '{release,id}' IS NOT DISTINCT FROM release::text)
);
ALTER TABLE delivery.versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE delivery.versions FORCE ROW LEVEL SECURITY;
CREATE POLICY pinned_versions ON delivery.versions FOR SELECT
    USING (tenant::text = current_setting('app.pinned_org', true));
CREATE POLICY pinned_approval ON delivery.versions FOR INSERT
    WITH CHECK (tenant::text = current_setting('app.pinned_org', true)
        AND approved_by::text = current_setting('request.jwt.claim.sub', true));
