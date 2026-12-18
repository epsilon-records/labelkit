-- Keep the existing approval RPC for installed clients. The desktop campaign
-- editor must confirm the same revision the user saw, even across sessions.
CREATE FUNCTION public.promote_approve_reviewed_post(p_id uuid, p_updated_at timestamptz)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_updated_at timestamptz;
BEGIN
	SELECT p.updated_at INTO v_updated_at
	FROM public.promote_posts p
	WHERE p.id = p_id AND app.has_role(p.org_id, ARRAY['owner', 'catalog_manager'])
	FOR UPDATE;
	IF NOT FOUND THEN
		RAISE EXCEPTION 'not allowed' USING ERRCODE = '42501';
	END IF;
	IF p_updated_at IS DISTINCT FROM v_updated_at THEN
		RAISE EXCEPTION 'this post changed; review it again before approving' USING ERRCODE = '55000';
	END IF;
	-- The row stays locked through the draft/status and role checks.
	PERFORM public.promote_approve_post(p_id);
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION public.promote_approve_reviewed_post(uuid, timestamptz) FROM PUBLIC, anon;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.promote_approve_reviewed_post(uuid, timestamptz) TO authenticated;
