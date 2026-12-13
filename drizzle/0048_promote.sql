CREATE TYPE "public"."promote_kind" AS ENUM('reel', 'image', 'video');--> statement-breakpoint
CREATE TYPE "public"."promote_platform" AS ENUM('instagram', 'tiktok');--> statement-breakpoint
CREATE TYPE "public"."promote_status" AS ENUM('draft', 'approved', 'publishing', 'published', 'failed', 'canceled');--> statement-breakpoint
CREATE TABLE "promote_accounts" (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"org_id" uuid NOT NULL,
	"platform" "promote_platform" NOT NULL,
	"external_id" text NOT NULL,
	"handle" text NOT NULL,
	"connected" boolean DEFAULT true NOT NULL,
	"token_expires_at" timestamp with time zone,
	"connected_by" uuid NOT NULL,
	"connected_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
CREATE TABLE "promote_posts" (
	"id" uuid PRIMARY KEY DEFAULT gen_random_uuid() NOT NULL,
	"org_id" uuid NOT NULL,
	"account_id" uuid NOT NULL,
	"kind" "promote_kind" NOT NULL,
	"caption" text DEFAULT '' NOT NULL,
	"media_path" text NOT NULL,
	"release_ref" text,
	"scheduled_at" timestamp with time zone NOT NULL,
	"status" "promote_status" DEFAULT 'draft' NOT NULL,
	"attempts" integer DEFAULT 0 NOT NULL,
	"last_error" text,
	"platform_post_id" text,
	"permalink" text,
	"created_by" uuid NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL,
	"approved_by" uuid,
	"approved_at" timestamp with time zone,
	"claimed_at" timestamp with time zone,
	"pending_ref" text,
	"pending_since" timestamp with time zone,
	"published_at" timestamp with time zone,
	CONSTRAINT "promote_posts_caption_length" CHECK (char_length("promote_posts"."caption") <= 2200),
	CONSTRAINT "promote_posts_approved_consistent" CHECK (("promote_posts"."status" = 'draft' AND "promote_posts"."approved_at" IS NULL AND "promote_posts"."approved_by" IS NULL) OR ("promote_posts"."status" <> 'draft' AND "promote_posts"."status" <> 'canceled' AND "promote_posts"."approved_at" IS NOT NULL AND "promote_posts"."approved_by" IS NOT NULL) OR "promote_posts"."status" = 'canceled')
);
--> statement-breakpoint
CREATE TABLE "promote_tokens" (
	"account_id" uuid PRIMARY KEY NOT NULL,
	"secret_id" uuid NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
ALTER TABLE "promote_accounts" ADD CONSTRAINT "promote_accounts_org_id_orgs_id_fk" FOREIGN KEY ("org_id") REFERENCES "public"."orgs"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "promote_posts" ADD CONSTRAINT "promote_posts_org_id_orgs_id_fk" FOREIGN KEY ("org_id") REFERENCES "public"."orgs"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "promote_posts" ADD CONSTRAINT "promote_posts_account_id_promote_accounts_id_fk" FOREIGN KEY ("account_id") REFERENCES "public"."promote_accounts"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
ALTER TABLE "promote_tokens" ADD CONSTRAINT "promote_tokens_account_id_promote_accounts_id_fk" FOREIGN KEY ("account_id") REFERENCES "public"."promote_accounts"("id") ON DELETE cascade ON UPDATE no action;--> statement-breakpoint
CREATE UNIQUE INDEX "promote_accounts_org_platform_external_idx" ON "promote_accounts" USING btree ("org_id","platform","external_id");--> statement-breakpoint
CREATE INDEX "promote_accounts_org_idx" ON "promote_accounts" USING btree ("org_id");--> statement-breakpoint
CREATE INDEX "promote_posts_org_scheduled_idx" ON "promote_posts" USING btree ("org_id","scheduled_at");--> statement-breakpoint
CREATE INDEX "promote_posts_due_idx" ON "promote_posts" USING btree ("status","scheduled_at");--> statement-breakpoint
-- Promote (knowledge labelkit 0070). Reads go through Supabase's API: members of a label read its
-- accounts and posts (no TO clause, like every read policy here). There are no write policies for
-- the API roles: the Mac app changes posts only through the promote_* functions below, which check
-- the caller's role themselves. promote_tokens has RLS and no policies at all, so only the service
-- role (the Supabase functions that connect accounts and publish) can reach a token.
ALTER TABLE promote_accounts ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
ALTER TABLE promote_tokens ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
ALTER TABLE promote_posts ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
CREATE POLICY promote_accounts_member_read ON promote_accounts FOR SELECT USING (
	app.has_role(org_id, ARRAY['owner', 'catalog_manager', 'rights_admin', 'viewer'])
);--> statement-breakpoint
CREATE POLICY promote_posts_member_read ON promote_posts FOR SELECT USING (
	app.has_role(org_id, ARRAY['owner', 'catalog_manager', 'rights_admin', 'viewer'])
);--> statement-breakpoint
GRANT SELECT ON promote_accounts, promote_posts TO authenticated;--> statement-breakpoint
REVOKE ALL ON promote_tokens FROM anon, authenticated;--> statement-breakpoint
GRANT USAGE ON SCHEMA app TO authenticated;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.current_user_id(), app.has_role(uuid, text[]), app.pinned_org() TO authenticated;--> statement-breakpoint

-- Edits a draft, or creates one when p_id is null. Editing an approved post sends it back to draft,
-- so nothing is published that a person has not approved as it now reads.
CREATE OR REPLACE FUNCTION public.promote_save_post(
	p_id uuid, p_org uuid, p_account uuid, p_kind promote_kind, p_caption text, p_media_path text,
	p_scheduled_at timestamptz, p_release_ref text
) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_id uuid;
	v_status public.promote_status;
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
	IF p_media_path IS NULL OR split_part(p_media_path, '/', 1) <> p_org::text THEN
		RAISE EXCEPTION 'media must be in the label''s folder' USING ERRCODE = '22023';
	END IF;
	IF p_id IS NULL THEN
		INSERT INTO public.promote_posts (org_id, account_id, kind, caption, media_path, release_ref, scheduled_at, created_by)
		VALUES (p_org, p_account, p_kind, coalesce(p_caption, ''), p_media_path, p_release_ref, p_scheduled_at, app.current_user_id())
		RETURNING id INTO v_id;
		RETURN v_id;
	END IF;
	SELECT p.status INTO v_status FROM public.promote_posts p WHERE p.id = p_id AND p.org_id = p_org FOR UPDATE;
	IF NOT FOUND THEN
		RAISE EXCEPTION 'unknown post' USING ERRCODE = '22023';
	END IF;
	IF v_status NOT IN ('draft', 'approved', 'failed') THEN
		RAISE EXCEPTION 'a % post cannot be edited', v_status USING ERRCODE = '55000';
	END IF;
	UPDATE public.promote_posts SET
		account_id = p_account, kind = p_kind, caption = coalesce(p_caption, ''), media_path = p_media_path,
		release_ref = p_release_ref, scheduled_at = p_scheduled_at, status = 'draft',
		approved_by = NULL, approved_at = NULL, attempts = 0, last_error = NULL, pending_ref = NULL,
		pending_since = NULL, updated_at = now()
	WHERE id = p_id;
	RETURN p_id;
END
$$;--> statement-breakpoint

CREATE OR REPLACE FUNCTION public.promote_approve_post(p_id uuid) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_org uuid;
	v_status public.promote_status;
BEGIN
	SELECT p.org_id, p.status INTO v_org, v_status FROM public.promote_posts p WHERE p.id = p_id FOR UPDATE;
	IF NOT FOUND OR NOT app.has_role(v_org, ARRAY['owner', 'catalog_manager']) THEN
		RAISE EXCEPTION 'not allowed' USING ERRCODE = '42501';
	END IF;
	IF v_status <> 'draft' THEN
		RAISE EXCEPTION 'only a draft can be approved' USING ERRCODE = '55000';
	END IF;
	UPDATE public.promote_posts SET status = 'approved', approved_by = app.current_user_id(), approved_at = now(), updated_at = now()
	WHERE id = p_id;
END
$$;--> statement-breakpoint

CREATE OR REPLACE FUNCTION public.promote_cancel_post(p_id uuid) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_org uuid;
	v_status public.promote_status;
BEGIN
	SELECT p.org_id, p.status INTO v_org, v_status FROM public.promote_posts p WHERE p.id = p_id FOR UPDATE;
	IF NOT FOUND OR NOT app.has_role(v_org, ARRAY['owner', 'catalog_manager']) THEN
		RAISE EXCEPTION 'not allowed' USING ERRCODE = '42501';
	END IF;
	IF v_status NOT IN ('draft', 'approved', 'failed') THEN
		RAISE EXCEPTION 'a % post cannot be canceled', v_status USING ERRCODE = '55000';
	END IF;
	UPDATE public.promote_posts SET status = 'canceled', updated_at = now() WHERE id = p_id;
END
$$;--> statement-breakpoint

-- An owner may connect an account; the connect function asks before it sends anyone to a platform.
CREATE OR REPLACE FUNCTION public.promote_can_connect(p_org uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = '' AS $$
	SELECT app.has_role(p_org, ARRAY['owner'])
$$;--> statement-breakpoint

REVOKE ALL ON FUNCTION public.promote_save_post(uuid, uuid, uuid, promote_kind, text, text, timestamptz, text),
	public.promote_approve_post(uuid), public.promote_cancel_post(uuid), public.promote_can_connect(uuid) FROM PUBLIC, anon;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.promote_save_post(uuid, uuid, uuid, promote_kind, text, text, timestamptz, text),
	public.promote_approve_post(uuid), public.promote_cancel_post(uuid), public.promote_can_connect(uuid) TO authenticated;--> statement-breakpoint

-- Service role only: the Supabase functions that connect accounts and publish.
-- Stores or replaces an account's token as a Vault secret and returns the account id.
CREATE OR REPLACE FUNCTION public.promote_store_account(
	p_org uuid, p_platform promote_platform, p_external_id text, p_handle text, p_token jsonb,
	p_expires_at timestamptz, p_connected_by uuid
) RETURNS uuid
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_account uuid;
	v_secret uuid;
BEGIN
	INSERT INTO public.promote_accounts AS a (org_id, platform, external_id, handle, token_expires_at, connected_by)
	VALUES (p_org, p_platform, p_external_id, p_handle, p_expires_at, p_connected_by)
	ON CONFLICT (org_id, platform, external_id) DO UPDATE SET
		handle = excluded.handle, connected = true, token_expires_at = excluded.token_expires_at,
		connected_by = excluded.connected_by, connected_at = now()
	RETURNING a.id INTO v_account;
	SELECT t.secret_id INTO v_secret FROM public.promote_tokens t WHERE t.account_id = v_account;
	IF v_secret IS NULL THEN
		v_secret := vault.create_secret(p_token::text, 'promote:' || v_account::text);
		INSERT INTO public.promote_tokens (account_id, secret_id) VALUES (v_account, v_secret);
	ELSE
		PERFORM vault.update_secret(v_secret, p_token::text);
		UPDATE public.promote_tokens SET updated_at = now() WHERE account_id = v_account;
	END IF;
	RETURN v_account;
END
$$;--> statement-breakpoint

-- A refreshed token replaces the stored one; the account is otherwise unchanged.
CREATE OR REPLACE FUNCTION public.promote_update_token(p_account uuid, p_token jsonb, p_expires_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_secret uuid;
BEGIN
	SELECT t.secret_id INTO v_secret FROM public.promote_tokens t WHERE t.account_id = p_account;
	IF v_secret IS NULL THEN
		RAISE EXCEPTION 'no token for this account' USING ERRCODE = '22023';
	END IF;
	PERFORM vault.update_secret(v_secret, p_token::text);
	UPDATE public.promote_tokens SET updated_at = now() WHERE account_id = p_account;
	UPDATE public.promote_accounts SET token_expires_at = p_expires_at WHERE id = p_account;
END
$$;--> statement-breakpoint

CREATE OR REPLACE FUNCTION public.promote_account_token(p_account uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	v_token text;
BEGIN
	SELECT s.decrypted_secret INTO v_token
	FROM public.promote_tokens t JOIN vault.decrypted_secrets s ON s.id = t.secret_id
	WHERE t.account_id = p_account;
	RETURN v_token::jsonb;
END
$$;--> statement-breakpoint

CREATE OR REPLACE FUNCTION public.promote_disconnect_account(p_account uuid, p_reason text) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = '' AS $$
	UPDATE public.promote_accounts SET connected = false WHERE id = p_account;
	UPDATE public.promote_posts SET status = 'failed', last_error = p_reason, updated_at = now()
	WHERE account_id = p_account AND status IN ('approved', 'publishing');
$$;--> statement-breakpoint

-- Claims the posts a run should work on: approved posts that are due (a new attempt), posts whose
-- media a platform is still processing (checked again a minute later), and posts left in
-- publishing for 15 minutes by a run that crashed. SKIP LOCKED keeps two runs off the same post.
CREATE OR REPLACE FUNCTION public.promote_claim_due(p_limit integer) RETURNS SETOF public.promote_posts
LANGUAGE sql SECURITY DEFINER SET search_path = '' AS $$
	UPDATE public.promote_posts p SET
		status = 'publishing',
		attempts = CASE WHEN p.status = 'approved' THEN p.attempts + 1 ELSE p.attempts END,
		claimed_at = now(), updated_at = now()
	WHERE p.id IN (
		SELECT q.id FROM public.promote_posts q JOIN public.promote_accounts a ON a.id = q.account_id
		WHERE a.connected AND (
			(q.status = 'approved' AND q.scheduled_at <= now())
			OR (q.status = 'publishing' AND q.pending_ref IS NOT NULL AND q.claimed_at < now() - interval '1 minute')
			OR (q.status = 'publishing' AND q.pending_ref IS NULL AND q.claimed_at < now() - interval '15 minutes')
		)
		ORDER BY q.scheduled_at
		LIMIT greatest(1, least(p_limit, 20))
		FOR UPDATE OF q SKIP LOCKED
	)
	RETURNING p.*
$$;--> statement-breakpoint

-- A platform accepted the media and is still processing it: keep the post in publishing and look
-- again on a later run.
CREATE OR REPLACE FUNCTION public.promote_mark_pending(p_id uuid, p_ref text) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = '' AS $$
	UPDATE public.promote_posts SET pending_ref = p_ref, pending_since = coalesce(pending_since, now()),
		claimed_at = now(), updated_at = now()
	WHERE id = p_id AND status = 'publishing';
$$;--> statement-breakpoint

-- Records a run's result. A failure is retried twice, 5 and then 30 minutes later, then left as
-- failed for a person to look at.
CREATE OR REPLACE FUNCTION public.promote_finish_post(
	p_id uuid, p_ok boolean, p_platform_post_id text, p_permalink text, p_error text
) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = '' AS $$
BEGIN
	IF p_ok THEN
		UPDATE public.promote_posts SET status = 'published', platform_post_id = p_platform_post_id,
			permalink = p_permalink, published_at = now(), last_error = NULL, pending_ref = NULL,
			pending_since = NULL, updated_at = now()
		WHERE id = p_id AND status = 'publishing';
	ELSE
		UPDATE public.promote_posts SET
			status = CASE WHEN attempts >= 3 THEN 'failed'::public.promote_status ELSE 'approved'::public.promote_status END,
			scheduled_at = CASE WHEN attempts >= 3 THEN scheduled_at
				ELSE now() + CASE attempts WHEN 1 THEN interval '5 minutes' ELSE interval '30 minutes' END END,
			last_error = left(p_error, 1000), pending_ref = NULL, pending_since = NULL, updated_at = now()
		WHERE id = p_id AND status = 'publishing';
	END IF;
END
$$;--> statement-breakpoint

REVOKE ALL ON FUNCTION public.promote_store_account(uuid, promote_platform, text, text, jsonb, timestamptz, uuid),
	public.promote_account_token(uuid), public.promote_update_token(uuid, jsonb, timestamptz),
	public.promote_disconnect_account(uuid, text),
	public.promote_claim_due(integer), public.promote_mark_pending(uuid, text),
	public.promote_finish_post(uuid, boolean, text, text, text)
	FROM PUBLIC, anon, authenticated;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.promote_store_account(uuid, promote_platform, text, text, jsonb, timestamptz, uuid),
	public.promote_account_token(uuid), public.promote_update_token(uuid, jsonb, timestamptz),
	public.promote_disconnect_account(uuid, text),
	public.promote_claim_due(integer), public.promote_mark_pending(uuid, text),
	public.promote_finish_post(uuid, boolean, text, text, text)
	TO service_role;--> statement-breakpoint

-- Media lives in a private bucket under <org id>/. Writers upload and remove there; members read.
-- The local stack runs without Storage, so this applies only where the storage schema exists.
DO $$
BEGIN
	IF to_regclass('storage.buckets') IS NULL THEN
		RETURN;
	END IF;
	INSERT INTO storage.buckets (id, name, public, file_size_limit, allowed_mime_types)
	VALUES ('promote-media', 'promote-media', false, 536870912, ARRAY['image/jpeg', 'video/mp4', 'video/quicktime'])
	ON CONFLICT (id) DO NOTHING;
	EXECUTE $p$CREATE POLICY promote_media_read ON storage.objects FOR SELECT TO authenticated USING (
		bucket_id = 'promote-media'
		AND CASE WHEN (storage.foldername(name))[1] ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' THEN app.has_role(((storage.foldername(name))[1])::uuid, ARRAY['owner', 'catalog_manager', 'rights_admin', 'viewer']) ELSE false END)$p$;
	EXECUTE $p$CREATE POLICY promote_media_insert ON storage.objects FOR INSERT TO authenticated WITH CHECK (
		bucket_id = 'promote-media'
		AND CASE WHEN (storage.foldername(name))[1] ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' THEN app.has_role(((storage.foldername(name))[1])::uuid, ARRAY['owner', 'catalog_manager']) ELSE false END)$p$;
	EXECUTE $p$CREATE POLICY promote_media_delete ON storage.objects FOR DELETE TO authenticated USING (
		bucket_id = 'promote-media'
		AND CASE WHEN (storage.foldername(name))[1] ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' THEN app.has_role(((storage.foldername(name))[1])::uuid, ARRAY['owner', 'catalog_manager']) ELSE false END)$p$;
END
$$;
