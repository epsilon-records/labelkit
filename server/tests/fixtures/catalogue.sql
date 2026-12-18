-- Only in the queue tests' newly created database. Use the existing ERN
-- fixture as the source for the delivery fields absent from web migrations.
DO $$ BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='labelkit_app') THEN
        CREATE ROLE labelkit_app NOLOGIN;
    END IF;
END $$;
CREATE SCHEMA app;
CREATE FUNCTION app.current_user_id() RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT nullif(current_setting('request.jwt.claim.sub',true),'')::uuid
$$;
CREATE FUNCTION app.pinned_org() RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT nullif(current_setting('app.pinned_org',true),'')::uuid
$$;
GRANT USAGE ON SCHEMA app TO labelkit_app;

CREATE TABLE orgs(id uuid, closed_at timestamptz);
CREATE TABLE memberships(org_id uuid, user_id uuid, role text, onboarded_at timestamptz);
CREATE TABLE releases(id uuid, org_id uuid, label_id uuid, upc text, catalog_number text,
    title text, version_title text, type text, release_date date, genre text, subgenre text,
    metadata_language text, parental_warning text, display_artist_name text, delivery_version integer);
CREATE TABLE labels(id uuid, org_id uuid, name text);
CREATE TABLE release_tracks(org_id uuid, release_id uuid, recording_id uuid, disc int, position int);
CREATE TABLE recordings(id uuid, org_id uuid, isrc text, title text, version_title text,
    duration_ms int, genre text, subgenre text, ai_use text, recording_type text,
    metadata_language text, parental_warning text, display_artist_name text);
CREATE TABLE credits(id uuid, org_id uuid, release_id uuid, recording_id uuid, party_id uuid,
    role text, position int, approved_at timestamptz);
CREATE TABLE parties(id uuid, org_id uuid, display_name text);
CREATE TABLE recording_compositions(org_id uuid, recording_id uuid, composition_id uuid);
CREATE TABLE compositions(id uuid, org_id uuid, iswc text);
CREATE TABLE composition_writers(org_id uuid, composition_id uuid);
CREATE TABLE rights_shares(org_id uuid, recording_id uuid, composition_id uuid);

GRANT SELECT ON ALL TABLES IN SCHEMA public TO labelkit_app;
DO $$ DECLARE t text;
BEGIN
    FOR t IN SELECT tablename FROM pg_tables WHERE schemaname='public' LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY',t);
        EXECUTE format('CREATE POLICY pinned ON %I FOR SELECT TO labelkit_app USING (%I=app.pinned_org())',
            t, CASE WHEN t='orgs' THEN 'id' ELSE 'org_id' END);
    END LOOP;
END $$;

CREATE FUNCTION fixture(data jsonb) RETURNS void LANGUAGE plpgsql AS $$
DECLARE org uuid := (data->>'org_id')::uuid;
BEGIN
    INSERT INTO orgs VALUES (org,NULL);
    INSERT INTO memberships VALUES (org,'10000000-0000-7000-8000-000000000001','owner',now());
    INSERT INTO releases SELECT * FROM jsonb_populate_record(NULL::releases,
        data->'release' || '{"delivery_version":7}'::jsonb);
    INSERT INTO labels SELECT * FROM jsonb_populate_record(NULL::labels,data->'label');
    INSERT INTO release_tracks SELECT * FROM jsonb_populate_recordset(NULL::release_tracks,data->'tracks');
    INSERT INTO recordings SELECT * FROM jsonb_populate_recordset(NULL::recordings,data->'recordings');
    INSERT INTO credits SELECT * FROM jsonb_populate_recordset(NULL::credits,data->'credits');
    INSERT INTO parties SELECT * FROM jsonb_populate_recordset(NULL::parties,data->'parties');
END $$;
