CREATE TABLE "org_invitations" (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"org_id" uuid NOT NULL,
	"user_id" uuid NOT NULL,
	"role" "role" NOT NULL,
	"invited_by" uuid NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "org_invitations_org_user_key" UNIQUE("org_id","user_id"),
	CONSTRAINT "org_invitations_not_agent" CHECK ("org_invitations"."role" <> 'agent')
);
--> statement-breakpoint
ALTER TABLE "org_invitations" ADD CONSTRAINT "org_invitations_org_id_orgs_id_fk" FOREIGN KEY ("org_id") REFERENCES "public"."orgs"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE INDEX "org_invitations_user_idx" ON "org_invitations" USING btree ("user_id");--> statement-breakpoint

-- Label invitations, step 1 of 3 (labelkit#288, knowledge labelkit 0058): the table, its row-level
-- security and the functions the invited account uses. Nothing writes an invitation yet and no
-- membership changes: the invite action (step 2) and the person's page (step 3) come later.
--
-- Seats: pending invitations are to count against the plan's seat limit, but that check is
-- application code (countMembers in plans.ts, used by the members page), so it moves in step 2.
-- No expiry: a pending invitation stays until it is accepted, declined or withdrawn.
ALTER TABLE org_invitations ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
REVOKE ALL ON TABLE org_invitations FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_auth_email, labelkit_metrics_ingest;--> statement-breakpoint
GRANT SELECT, INSERT, DELETE ON org_invitations TO labelkit_app;--> statement-breakpoint

-- Whether an account already has a membership in an org. SECURITY DEFINER so the insert policy can
-- ask about any account without the caller reading memberships beyond their own view. It answers
-- only an owner of that org (honouring the label session pin, as has_role does); everyone else gets
-- false, so the function cannot be called directly to learn who belongs to a label.
CREATE FUNCTION app.is_member_of_org_as(target_org uuid, target_user uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
	SELECT app.has_role(target_org, ARRAY['owner']) AND EXISTS (
		SELECT 1 FROM public.memberships m WHERE m.org_id = target_org AND m.user_id = target_user
	)
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.is_member_of_org_as(uuid, uuid) FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.is_member_of_org_as(uuid, uuid) TO labelkit_app;--> statement-breakpoint

-- The invited account reads its own row; an owner reads their own org's. Both honour the label
-- session pin (0040): a session pinned to one label sees that label's invitations only.
CREATE POLICY org_invitations_read ON org_invitations FOR SELECT TO labelkit_app USING (
	(user_id = app.current_user_id() AND (app.pinned_org() IS NULL OR org_id = app.pinned_org()))
	OR app.has_role(org_id, ARRAY['owner'])
);--> statement-breakpoint
-- Only an owner of the org invites, in that org, as themselves, and not someone already in it.
CREATE POLICY org_invitations_owner_insert ON org_invitations FOR INSERT TO labelkit_app WITH CHECK (
	app.has_role(org_id, ARRAY['owner'])
	AND invited_by = app.current_user_id()
	AND NOT app.is_member_of_org_as(org_id, user_id)
);--> statement-breakpoint
-- Withdrawing: owners of the org only. The invited account declines through the function below.
CREATE POLICY org_invitations_owner_delete ON org_invitations FOR DELETE TO labelkit_app USING (
	app.has_role(org_id, ARRAY['owner'])
);--> statement-breakpoint

-- The signed-in account's own pending invitations: label name, who invited them (an account id; the
-- app looks up the display name, as the members page does for emails) and the role. This is all an
-- invitee can learn before accepting: no read on orgs or memberships is granted to them.
CREATE FUNCTION app.my_org_invitations()
RETURNS TABLE (id uuid, label_name text, invited_by uuid, role public.role, created_at timestamptz)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
	SELECT i.id, o.name, i.invited_by, i.role, i.created_at
	FROM public.org_invitations i
	JOIN public.orgs o ON o.id = i.org_id
	WHERE i.user_id = app.current_user_id()
		AND (app.pinned_org() IS NULL OR i.org_id = app.pinned_org())
	ORDER BY i.created_at, i.id
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.my_org_invitations() FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.my_org_invitations() TO labelkit_app;--> statement-breakpoint

-- Accept: deletes the caller's own invitation and inserts the membership with the invited role, in
-- one statement-level transaction. Another account's invitation, an unknown id or a second call
-- finds no row and returns false: nothing is raised, nothing is added. The audit entry carries the
-- role only, never an address.
CREATE FUNCTION app.accept_org_invitation(target_invitation uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	uid uuid := app.current_user_id();
	inv public.org_invitations%ROWTYPE;
BEGIN
	IF uid IS NULL THEN
		RETURN false;
	END IF;
	DELETE FROM public.org_invitations i
	WHERE i.id = target_invitation AND i.user_id = uid
		AND (app.pinned_org() IS NULL OR i.org_id = app.pinned_org())
	RETURNING * INTO inv;
	IF NOT FOUND THEN
		RETURN false;
	END IF;
	INSERT INTO public.memberships (org_id, user_id, role) VALUES (inv.org_id, uid, inv.role)
	ON CONFLICT (org_id, user_id) DO NOTHING;
	INSERT INTO public.audit_log (id, org_id, actor_id, actor_kind, entity, entity_id, action, after)
	VALUES (
		gen_random_uuid(), inv.org_id, uid::text, 'user', 'org_invitation', inv.id::text,
		'invitation_accept', jsonb_build_object('role', inv.role)
	);
	RETURN true;
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.accept_org_invitation(uuid) FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.accept_org_invitation(uuid) TO labelkit_app;--> statement-breakpoint

CREATE FUNCTION app.decline_org_invitation(target_invitation uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	uid uuid := app.current_user_id();
	inv public.org_invitations%ROWTYPE;
BEGIN
	IF uid IS NULL THEN
		RETURN false;
	END IF;
	DELETE FROM public.org_invitations i
	WHERE i.id = target_invitation AND i.user_id = uid
		AND (app.pinned_org() IS NULL OR i.org_id = app.pinned_org())
	RETURNING * INTO inv;
	IF NOT FOUND THEN
		RETURN false;
	END IF;
	INSERT INTO public.audit_log (id, org_id, actor_id, actor_kind, entity, entity_id, action, before)
	VALUES (
		gen_random_uuid(), inv.org_id, uid::text, 'user', 'org_invitation', inv.id::text,
		'invitation_decline', jsonb_build_object('role', inv.role)
	);
	RETURN true;
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.decline_org_invitation(uuid) FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.decline_org_invitation(uuid) TO labelkit_app;
