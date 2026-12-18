-- Bootstrap once in an empty database. Private to one partner's workers.
CREATE SCHEMA delivery;
CREATE SEQUENCE delivery.ids;
CREATE TABLE delivery.jobs (
    tenant text NOT NULL,
    release text NOT NULL,
    id bigint PRIMARY KEY,
    payload jsonb NOT NULL,
    reference text GENERATED ALWAYS AS (payload #>> '{state,Accepted}') STORED,
    UNIQUE (tenant, reference),
    CHECK ((payload->>'id')::bigint = id),
    CHECK (payload #>> '{submission,tenant_id}' = tenant),
    CHECK (payload #>> '{submission,release_id}' = release)
);
CREATE INDEX jobs_history ON delivery.jobs (tenant, release, id);
ALTER TABLE delivery.jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE delivery.jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_jobs ON delivery.jobs
    USING (tenant = nullif(current_setting('app.pinned_org', true), ''));
