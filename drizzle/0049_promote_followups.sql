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

REVOKE ALL ON FUNCTION public.promote_fail_post_final(uuid, uuid, text)
	FROM PUBLIC, anon, authenticated;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.promote_fail_post_final(uuid, uuid, text)
	TO service_role;--> statement-breakpoint

-- A post that ended unconfirmed (it may be live) can't be edited back into a draft and sent again;
-- it can only be canceled.
CREATE OR REPLACE FUNCTION public.promote_save_post(
	p_id uuid, p_org uuid, p_account uuid, p_kind promote_kind, p_caption text, p_media_path text,
	p_scheduled_at timestamptz, p_release_ref text
) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_id uuid;
	v_status public.promote_status;
	v_pending text;
BEGIN
	IF NOT app.has_role(p_org, ARRAY['owner', 'catalog_manager']) THEN
		RAISE EXCEPTION 'not allowed' USING ERRCODE = '42501';
	END IF;
	IF NOT EXISTS (SELECT 1 FROM public.promote_accounts a WHERE a.id = p_account AND a.org_id = p_org) THEN
		RAISE EXCEPTION 'unknown account' USING ERRCODE = '22023';
	END IF;
	IF NOT EXISTS (
		SELECT 1 FROM public.promote_accounts a WHERE a.id = p_account
			AND ((a.platform = 'instagram' AND p_kind IN ('reel', 'image')) OR (a.platform = 'tiktok' AND p_kind = 'video'))
	) THEN
		RAISE EXCEPTION 'Instagram takes reels and images, TikTok takes videos' USING ERRCODE = '22023';
	END IF;
	IF NOT app.promote_media_path_ok(p_org, p_media_path) THEN
		RAISE EXCEPTION 'media must be a file uploaded to the label''s folder' USING ERRCODE = '22023';
	END IF;
	IF p_id IS NULL THEN
		INSERT INTO public.promote_posts (org_id, account_id, kind, caption, media_path, release_ref, scheduled_at, created_by)
		VALUES (p_org, p_account, p_kind, coalesce(p_caption, ''), p_media_path, p_release_ref, p_scheduled_at, app.current_user_id())
		RETURNING id INTO v_id;
		RETURN v_id;
	END IF;
	SELECT p.status, p.pending_ref INTO v_status, v_pending FROM public.promote_posts p WHERE p.id = p_id AND p.org_id = p_org FOR UPDATE;
	IF NOT FOUND THEN
		RAISE EXCEPTION 'unknown post' USING ERRCODE = '22023';
	END IF;
	IF v_status NOT IN ('draft', 'approved', 'failed') THEN
		RAISE EXCEPTION 'a % post cannot be edited', v_status USING ERRCODE = '55000';
	END IF;
	IF v_status = 'failed' AND v_pending IS NOT NULL THEN
		RAISE EXCEPTION 'this post may already be live; check the account, then cancel it and make a new one if it is not'
			USING ERRCODE = '55000';
	END IF;
	UPDATE public.promote_posts SET
		account_id = p_account, kind = p_kind, caption = coalesce(p_caption, ''), media_path = p_media_path,
		release_ref = p_release_ref, scheduled_at = p_scheduled_at, status = 'draft',
		approved_by = NULL, approved_at = NULL, attempts = 0, last_error = NULL, pending_ref = NULL,
		pending_since = NULL, claim_token = NULL, updated_at = now()
	WHERE id = p_id;
	RETURN p_id;
END
$$;
