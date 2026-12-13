-- Promote follow-ups (knowledge labelkit 0070).
-- A post whose media a platform is processing is looked at again after 2 minutes, not 1: a run
-- spends at most a minute on a post, so a second run can't pick it up while the first is working.
CREATE OR REPLACE FUNCTION public.promote_claim_next() RETURNS SETOF public.promote_posts
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
BEGIN
	UPDATE public.promote_posts SET status = 'failed', last_error = 'posting stopped three times without a result',
		claim_token = NULL, updated_at = now()
	WHERE status = 'publishing' AND pending_ref IS NULL AND claimed_at < now() - interval '15 minutes' AND attempts >= 3;
	RETURN QUERY
	UPDATE public.promote_posts p SET
		status = 'publishing',
		attempts = CASE WHEN p.pending_ref IS NULL THEN p.attempts + 1 ELSE p.attempts END,
		claim_token = gen_random_uuid(), claimed_at = now(), updated_at = now()
	WHERE p.id = (
		SELECT q.id FROM public.promote_posts q
			JOIN public.promote_accounts a ON a.id = q.account_id
			JOIN public.orgs o ON o.id = q.org_id
		WHERE a.connected AND o.closed_at IS NULL AND (
			(q.status = 'approved' AND q.scheduled_at <= now())
			OR (q.status = 'publishing' AND q.pending_ref IS NOT NULL AND q.claimed_at < now() - interval '2 minutes')
			OR (q.status = 'publishing' AND q.pending_ref IS NULL AND q.claimed_at < now() - interval '15 minutes')
		)
		ORDER BY q.scheduled_at
		LIMIT 1
		FOR UPDATE OF q SKIP LOCKED
	)
	RETURNING p.*;
END
$$;--> statement-breakpoint

-- Ends a post that may already be on the platform (it was handed over, then the result was lost or
-- never came) without trying again, so it can't go out twice. The reference stays for a person to
-- check against the account.
CREATE OR REPLACE FUNCTION public.promote_fail_post_final(p_id uuid, p_claim uuid, p_error text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
BEGIN
	UPDATE public.promote_posts SET status = 'failed', last_error = left(p_error, 1000), claim_token = NULL,
		updated_at = now()
	WHERE id = p_id AND status = 'publishing' AND claim_token = p_claim;
	RETURN FOUND;
END
$$;--> statement-breakpoint

-- Whether a run still holds its claim on a post: checked right before the step that makes a post public.
CREATE OR REPLACE FUNCTION public.promote_claim_held(p_id uuid, p_claim uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
	SELECT EXISTS (SELECT 1 FROM public.promote_posts WHERE id = p_id AND status = 'publishing' AND claim_token = p_claim)
$$;--> statement-breakpoint

REVOKE ALL ON FUNCTION public.promote_fail_post_final(uuid, uuid, text), public.promote_claim_held(uuid, uuid)
	FROM PUBLIC, anon, authenticated;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.promote_fail_post_final(uuid, uuid, text), public.promote_claim_held(uuid, uuid)
	TO service_role;
