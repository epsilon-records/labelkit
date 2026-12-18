-- Infrastructure only, PostgreSQL 17 after 0058. Run with psql -X -v ON_ERROR_STOP=1.
-- No password here. Refuse collisions and privilege drift instead of repairing roles.
BEGIN;
SET LOCAL search_path = pg_catalog;
DO $$
DECLARE
  worker oid := 'labelkit_sender_worker'::regrole;
  login oid;
BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE oid=worker AND NOT
    (rolcanlogin OR rolinherit OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls))
    OR EXISTS (SELECT FROM pg_auth_members WHERE member=worker)
    OR NOT has_schema_privilege(worker,'sender_ops','USAGE') THEN
    RAISE EXCEPTION 'Check migration 0058 and worker privileges';
  END IF;

  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='labelkit_sender_login') THEN
    CREATE ROLE labelkit_sender_login LOGIN NOINHERIT NOSUPERUSER NOCREATEDB
      NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD NULL;
    COMMENT ON ROLE labelkit_sender_login IS 'LabelKit managed sender login EPSILON-526';
    GRANT labelkit_sender_worker TO labelkit_sender_login WITH INHERIT FALSE, SET TRUE, ADMIN FALSE;
  END IF;

  SELECT oid INTO login FROM pg_roles WHERE rolname='labelkit_sender_login'
    AND rolcanlogin AND NOT (rolinherit OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)
    AND shobj_description(oid,'pg_authid')='LabelKit managed sender login EPSILON-526';
  IF login IS NULL OR has_schema_privilege(login,'sender_ops','USAGE')
    OR EXISTS (SELECT FROM pg_db_role_setting WHERE setrole=login)
    OR EXISTS (SELECT FROM pg_shdepend WHERE refclassid='pg_authid'::regclass
      AND refobjid=login AND deptype IN ('o','a','i'))
    OR (SELECT count(*) FROM pg_auth_members WHERE member=login) <> 1
    OR NOT EXISTS (SELECT FROM pg_auth_members WHERE member=login AND roleid=worker
      AND set_option AND NOT inherit_option AND NOT admin_option) THEN
    RAISE EXCEPTION 'Unexpected sender login or privileges. Stop for review.';
  END IF;
END $$;
COMMIT;
