-- A re-invitation, reopening or return to an earlier domain must not revive
-- credentials. Cover every writer, including the domain provisioning functions.
-- Only this trigger can reach the owner-only tables on an app role's behalf.
CREATE FUNCTION app.end_label_access() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
  label_id uuid;
  person_id uuid;
BEGIN
  IF TG_TABLE_NAME = 'memberships' THEN
    label_id := OLD.org_id;
    person_id := OLD.user_id;
  ELSE
    label_id := OLD.id;
  END IF;

  -- Spend tickets first. If an exchange is already spending one, wait for
  -- it to commit before the next statement looks for the resulting session.
  UPDATE public.label_handoffs SET used_at = now()
    WHERE org_id = label_id AND (person_id IS NULL OR user_id = person_id)
      AND used_at IS NULL;
  UPDATE public.label_sessions SET revoked_at = now()
    WHERE org_id = label_id AND (person_id IS NULL OR user_id = person_id)
      AND revoked_at IS NULL;
  RETURN NULL;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION app.end_label_access() FROM PUBLIC, anon, authenticated, service_role, labelkit_app;
--> statement-breakpoint
CREATE TRIGGER end_removed_member_access AFTER DELETE ON public.memberships
  FOR EACH ROW EXECUTE FUNCTION app.end_label_access();
--> statement-breakpoint
CREATE TRIGGER end_changed_member_access AFTER UPDATE OF onboarded_at, org_id, user_id ON public.memberships
  FOR EACH ROW WHEN (OLD.org_id IS DISTINCT FROM NEW.org_id OR OLD.user_id IS DISTINCT FROM NEW.user_id
    OR (OLD.onboarded_at IS NOT NULL AND NEW.onboarded_at IS NULL))
  EXECUTE FUNCTION app.end_label_access();
--> statement-breakpoint
CREATE TRIGGER end_changed_label_access AFTER UPDATE OF custom_domain, closed_at ON public.orgs
  FOR EACH ROW WHEN (OLD.custom_domain IS DISTINCT FROM NEW.custom_domain
    OR (OLD.closed_at IS NULL AND NEW.closed_at IS NOT NULL))
  EXECUTE FUNCTION app.end_label_access();
