CREATE TYPE "public"."proposal_risk" AS ENUM('low', 'sensitive');--> statement-breakpoint
CREATE TYPE "public"."proposal_status" AS ENUM('pending', 'accepted', 'rejected');--> statement-breakpoint
CREATE TABLE "proposed_changes" (
	"id" uuid PRIMARY KEY NOT NULL,
	"org_id" uuid NOT NULL,
	"entity" text NOT NULL,
	"entity_id" text NOT NULL,
	"before" jsonb NOT NULL,
	"after" jsonb NOT NULL,
	"risk" "proposal_risk" NOT NULL,
	"status" "proposal_status" DEFAULT 'pending' NOT NULL,
	"proposed_by" text NOT NULL,
	"proposed_by_kind" "actor_kind" NOT NULL,
	"reason" text,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"decided_by" uuid,
	"decided_at" timestamp with time zone,
	CONSTRAINT "proposed_changes_decided_consistent" CHECK (("proposed_changes"."status" = 'pending' AND "proposed_changes"."decided_at" IS NULL AND "proposed_changes"."decided_by" IS NULL) OR ("proposed_changes"."status" <> 'pending' AND "proposed_changes"."decided_at" IS NOT NULL AND "proposed_changes"."decided_by" IS NOT NULL)),
	CONSTRAINT "proposed_changes_snapshots_are_objects" CHECK (jsonb_typeof("proposed_changes"."before") = 'object' AND jsonb_typeof("proposed_changes"."after") = 'object')
);
--> statement-breakpoint
ALTER TABLE "proposed_changes" ADD CONSTRAINT "proposed_changes_org_id_orgs_id_fk" FOREIGN KEY ("org_id") REFERENCES "public"."orgs"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE INDEX "proposed_changes_org_status_idx" ON "proposed_changes" USING btree ("org_id","status","created_at");--> statement-breakpoint
CREATE INDEX "proposed_changes_entity_idx" ON "proposed_changes" USING btree ("org_id","entity","entity_id");--> statement-breakpoint

-- Approval inbox, step 1 of 3 (labelkit#281, knowledge labelkit 0055): the table of proposed changes,
-- its row-level security and nothing else. Nothing decides or applies a proposal yet, so the app role
-- gets SELECT and INSERT only: accepting and rejecting (step 2) adds the narrow UPDATE then.
ALTER TABLE proposed_changes ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
REVOKE ALL ON TABLE proposed_changes FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_auth_email, labelkit_metrics_ingest;--> statement-breakpoint
GRANT SELECT, INSERT ON proposed_changes TO labelkit_app;--> statement-breakpoint

-- Any member of the label reads its proposals; has_role honours the label session pin (0040), so a
-- session pinned to one label sees that label's proposals only.
CREATE POLICY proposed_changes_member_read ON proposed_changes FOR SELECT TO labelkit_app USING (
	app.has_role(org_id, ARRAY['owner', 'catalog_manager', 'rights_admin', 'viewer', 'agent'])
);--> statement-breakpoint
-- Whoever may write the catalogue may propose a change to it, in their own label, as themselves, and
-- only as a pending proposal: a decision is never part of the insert. A viewer cannot propose.
CREATE POLICY proposed_changes_writer_insert ON proposed_changes FOR INSERT TO labelkit_app WITH CHECK (
	app.has_role(org_id, ARRAY['owner', 'catalog_manager', 'rights_admin', 'agent'])
	AND status = 'pending'
	AND decided_at IS NULL
	AND decided_by IS NULL
	AND (proposed_by_kind <> 'user' OR proposed_by = app.current_user_id()::text)
);
