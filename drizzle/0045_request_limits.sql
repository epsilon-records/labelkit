CREATE TABLE "request_limits" (
	"bucket" text PRIMARY KEY NOT NULL,
	"window_start" timestamp with time zone DEFAULT now() NOT NULL,
	"hits" integer NOT NULL,
	CONSTRAINT "request_limits_hits_positive" CHECK ("request_limits"."hits" > 0)
);
--> statement-breakpoint

-- The request limiter (labelkit#292, knowledge labelkit 0061): one counter table and one function,
-- reused by every limit. No per-process counters and no new vendor.
--
-- The table is closed: RLS on, no policy, every privilege revoked, so nothing but app.hit_rate_limit
-- (which runs as the table's owner) can read or write it.
ALTER TABLE request_limits ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
REVOKE ALL ON TABLE request_limits FROM PUBLIC, anon, authenticated, service_role, labelkit_app, labelkit_auth_email, labelkit_metrics_ingest;--> statement-breakpoint

-- Counts one hit on a bucket and answers how long to wait: 0 when the hit is allowed, otherwise the
-- whole seconds (at least 1) until the bucket's window ends.
--
-- Fixed window: a bucket's first hit opens a window of `win`; hits inside it count up; the first hit
-- after it ends starts a new window at 1. The upsert takes the row lock, so concurrent hits on one
-- bucket are counted one after another and the cap cannot be overshot. A refused hit is still
-- counted (it only matters to callers that commit it, such as sign-in limits); callers that raise on
-- a refusal, like the invitation trigger below, roll the count back with the statement, so only
-- accepted work is counted for them. now() is the transaction's start, so one transaction sees one
-- clock.
CREATE FUNCTION app.hit_rate_limit(bucket_key text, max_hits integer, win interval) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	opened timestamptz;
	seen integer;
BEGIN
	IF bucket_key IS NULL OR bucket_key = '' OR max_hits IS NULL OR max_hits < 1 OR win IS NULL OR win <= interval '0' THEN
		RAISE EXCEPTION 'invalid rate limit arguments' USING ERRCODE = '22023';
	END IF;
	INSERT INTO public.request_limits AS r (bucket, window_start, hits)
	VALUES (bucket_key, now(), 1)
	ON CONFLICT (bucket) DO UPDATE SET
		window_start = CASE WHEN r.window_start + win <= now() THEN now() ELSE r.window_start END,
		hits = CASE WHEN r.window_start + win <= now() THEN 1 ELSE r.hits + 1 END
	RETURNING r.window_start, r.hits INTO opened, seen;
	IF seen <= max_hits THEN
		RETURN 0;
	END IF;
	RETURN greatest(1, ceil(extract(epoch FROM (opened + win - now())))::integer);
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.hit_rate_limit(text, integer, interval) FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION app.hit_rate_limit(text, integer, interval) TO labelkit_app;--> statement-breakpoint

-- Invitations: 20 a day per label, enforced where the rows land so it holds whatever code inserts
-- them. The number lives in src/lib/server/request-limits.ts (invite_per_label_per_day) and is
-- changed here only by a new migration that replaces this function; tuning it is a config change
-- plus that one-line migration, never an edit to this file.
--
-- A refusal is SQLSTATE LK429 with the message 'rate_limited retry_after=<seconds>'.
-- Only an owner of the label counts: for anyone else the trigger steps aside and the insert policy
-- refuses the row, so another label's account cannot spend or probe this label's allowance. (A
-- BEFORE trigger runs ahead of the policy check, hence the explicit test.)
CREATE FUNCTION app.limit_org_invitations() RETURNS trigger
LANGUAGE plpgsql SET search_path = '' AS $$
DECLARE
	wait integer;
BEGIN
	IF current_user = 'labelkit_app' AND NOT app.has_role(NEW.org_id, ARRAY['owner']) THEN
		RETURN NEW;
	END IF;
	wait := app.hit_rate_limit('invite:' || NEW.org_id::text, 20, interval '1 day');
	IF wait > 0 THEN
		RAISE EXCEPTION 'rate_limited retry_after=%', wait USING ERRCODE = 'LK429';
	END IF;
	RETURN NEW;
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION app.limit_org_invitations() FROM PUBLIC, anon, authenticated, service_role;--> statement-breakpoint
CREATE TRIGGER org_invitations_rate_limit BEFORE INSERT ON org_invitations
	FOR EACH ROW EXECUTE FUNCTION app.limit_org_invitations();
