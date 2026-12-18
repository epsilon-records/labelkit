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

-- Disposable test host only. Seeded by the fixture administrator. There is
-- no server artwork catalogue or authoritative "latest master" selection.
-- Keep these inputs apart from the private queue and its worker privileges.
CREATE SCHEMA test_media;
CREATE TABLE test_media.selections (
    tenant uuid NOT NULL,
    release uuid NOT NULL,
    recording uuid,
    asset uuid NOT NULL,
    PRIMARY KEY (tenant, release, asset),
    format text NOT NULL,
    size_bytes bigint,
    sha256 text,
    UNIQUE NULLS NOT DISTINCT (tenant, release, recording),
    FOREIGN KEY (tenant, release) REFERENCES public.releases (org_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant, recording) REFERENCES public.recordings (org_id, id) ON DELETE CASCADE,
    CHECK ((recording IS NOT NULL AND format='wav' AND size_bytes IS NULL AND sha256 IS NULL)
        OR (recording IS NULL AND format IN ('jpg','png') AND size_bytes IS NOT NULL
            AND size_bytes BETWEEN 1 AND 50000000 AND sha256 IS NOT NULL AND sha256 ~ '^[0-9a-f]{64}$'))
);
ALTER TABLE test_media.selections ENABLE ROW LEVEL SECURITY;
ALTER TABLE test_media.selections FORCE ROW LEVEL SECURITY;
CREATE POLICY read_selection ON test_media.selections FOR SELECT TO labelkit_app
    USING (tenant=app.pinned_org() AND app.has_role(tenant, ARRAY['owner']));
GRANT USAGE ON SCHEMA test_media TO labelkit_app;
GRANT SELECT ON test_media.selections TO labelkit_app;
