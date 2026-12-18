ALTER TABLE "proposed_changes" ADD COLUMN "target_version" text;--> statement-breakpoint
-- Only the decision is mutable. Existing unversioned proposals can be dismissed.
GRANT UPDATE (status, decided_by, decided_at) ON proposed_changes TO labelkit_app;
--> statement-breakpoint
CREATE POLICY proposed_changes_decide ON proposed_changes FOR UPDATE TO labelkit_app
USING (
 status = 'pending' AND app.has_role(org_id, ARRAY['owner','catalog_manager'])
)
WITH CHECK (
 decided_by = app.current_user_id() AND decided_at IS NOT NULL
 AND app.has_role(org_id, ARRAY['owner','catalog_manager'])
 AND (status = 'rejected' OR (
   status = 'accepted' AND target_version IS NOT NULL AND entity = 'release' AND risk = 'low'
   AND jsonb_typeof("before"->'title') = 'string' AND jsonb_typeof("after"->'title') = 'string'
   AND "before" - 'title' = '{}'::jsonb AND "after" - 'title' = '{}'::jsonb
   AND "before" <> "after"
 ))
);
