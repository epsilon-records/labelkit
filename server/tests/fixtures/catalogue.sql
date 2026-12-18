-- Insert only into real migrated columns. No delivery facts here.
CREATE FUNCTION fixture(data jsonb) RETURNS void LANGUAGE plpgsql AS $$
DECLARE org uuid := (data->>'org_id')::uuid;
BEGIN
    INSERT INTO orgs(id,name,slug) VALUES (org,'Fixture', 'fixture-' || left(org::text,8));
    INSERT INTO memberships(org_id,user_id,role,onboarded_at)
        VALUES (org,'10000000-0000-7000-8000-000000000001','owner',now()),
               (org,'10000000-0000-7000-8000-000000000002','owner',now());
    INSERT INTO labels(id,org_id,name)
        SELECT id,org_id,name FROM jsonb_populate_record(NULL::labels,data->'label');
    INSERT INTO releases(id,org_id,label_id,upc,title,version_title,type,release_date,genre)
        SELECT id,org_id,label_id,upc,title,version_title,type,release_date,genre
        FROM jsonb_populate_record(NULL::releases,data->'release');
    INSERT INTO recordings(id,org_id,isrc,title,version_title,duration_ms)
        SELECT id,org_id,isrc,title,version_title,duration_ms
        FROM jsonb_populate_recordset(NULL::recordings,data->'recordings');
    INSERT INTO release_tracks(org_id,release_id,recording_id,disc,position)
        SELECT org_id,release_id,recording_id,disc,position
        FROM jsonb_populate_recordset(NULL::release_tracks,data->'tracks');
    INSERT INTO parties(id,org_id,display_name,match_key)
        SELECT id,org_id,display_name,lower(display_name)
        FROM jsonb_populate_recordset(NULL::parties,data->'parties');
    INSERT INTO credits(id,org_id,recording_id,release_id,party_id,role,position,approved_at,source)
        SELECT id,org_id,recording_id,release_id,party_id,role,position,approved_at,'fixture'
        FROM jsonb_populate_recordset(NULL::credits,data->'credits');
END $$;
