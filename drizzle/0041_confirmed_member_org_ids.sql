-- Sign-in return address (labelkit#287, knowledge labelkit 0058): only a membership the person has
-- opened themselves (onboarded_at set) counts when the Send Email hook decides whether a label's own
-- domain may be the return address. A second function beside member_org_ids(), which stays as it is:
-- the sender choice still uses every membership. Same shape and grants as member_org_ids (0025).
CREATE FUNCTION app_auth_email.confirmed_member_org_ids(p_user uuid) RETURNS uuid[]
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
 SELECT coalesce(pg_catalog.array_agg(m.org_id ORDER BY m.org_id), '{}'::uuid[])
 FROM public.memberships m
 WHERE m.user_id = p_user AND m.onboarded_at IS NOT NULL;
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app_auth_email.confirmed_member_org_ids(uuid) FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_metrics_ingest;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app_auth_email.confirmed_member_org_ids(uuid) TO labelkit_auth_email;
