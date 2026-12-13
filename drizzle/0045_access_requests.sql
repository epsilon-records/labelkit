-- Access requests (decision 0068, EPSILON-276): LabelKit is invite only. The desktop app's
-- "Create account" screen asks for access by calling public.request_access(); Nate reads the
-- requests as the database owner and invites the ones he approves.
--
-- Nothing outside the owner reads or writes the table. The only way in is the function, which
-- checks its input, keeps one open request per address, and accepts a bounded number of requests
-- per hour overall. It answers the same whether or not the address already asked, so it says
-- nothing about who has requested access.
--
-- To list open requests (the database owner, in the SQL editor):
--
--   SELECT created_at, email, name, label FROM app.access_requests WHERE status = 'pending' ORDER BY created_at;
--
-- and to close one after inviting (or declining) it:
--
--   UPDATE app.access_requests SET status = 'approved', decided_at = now() WHERE id = '…';
CREATE TABLE app.access_requests (
	id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
	email text NOT NULL CHECK (length(email) BETWEEN 3 AND 254 AND email ~ '^[^@[:space:]]+@[^@[:space:]]+\.[^@[:space:]]+$'),
	name text NOT NULL CHECK (length(name) BETWEEN 1 AND 120),
	label text NOT NULL CHECK (length(label) BETWEEN 1 AND 120),
	status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'declined')),
	created_at timestamptz NOT NULL DEFAULT now(),
	decided_at timestamptz
);--> statement-breakpoint
CREATE UNIQUE INDEX access_requests_one_open_per_email ON app.access_requests (lower(email)) WHERE status = 'pending';--> statement-breakpoint
CREATE INDEX access_requests_created_at_idx ON app.access_requests (created_at);--> statement-breakpoint
ALTER TABLE app.access_requests ENABLE ROW LEVEL SECURITY;--> statement-breakpoint
REVOKE ALL ON TABLE app.access_requests FROM PUBLIC, anon, authenticated, service_role, labelkit_app;--> statement-breakpoint

CREATE FUNCTION public.request_access(email text, name text, label text) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = '' AS $$
-- The parameters share the table's column names, which PostgREST uses as the JSON keys; inside
-- the body, a bare name means the column.
#variable_conflict use_column
DECLARE
	clean_email text := lower(btrim(coalesce(email, '')));
	clean_name text := btrim(coalesce(name, ''));
	clean_label text := btrim(coalesce(label, ''));
BEGIN
	IF length(clean_email) NOT BETWEEN 3 AND 254
		OR clean_email !~ '^[^@[:space:]]+@[^@[:space:]]+\.[^@[:space:]]+$' THEN
		RAISE EXCEPTION 'invalid email' USING ERRCODE = '22023';
	END IF;
	IF length(clean_name) NOT BETWEEN 1 AND 120 THEN
		RAISE EXCEPTION 'invalid name' USING ERRCODE = '22023';
	END IF;
	IF length(clean_label) NOT BETWEEN 1 AND 120 THEN
		RAISE EXCEPTION 'invalid label' USING ERRCODE = '22023';
	END IF;
	-- A brake on abuse: at most 30 requests an hour across everyone.
	IF (SELECT count(*) FROM app.access_requests r WHERE r.created_at > now() - interval '1 hour') >= 30 THEN
		RAISE EXCEPTION 'too many requests, try again later' USING ERRCODE = '54000';
	END IF;
	INSERT INTO app.access_requests (email, name, label)
	VALUES (clean_email, clean_name, clean_label)
	ON CONFLICT (lower(email)) WHERE status = 'pending' DO NOTHING;
END
$$;--> statement-breakpoint
REVOKE ALL ON FUNCTION public.request_access(text, text, text) FROM PUBLIC, anon, authenticated, service_role, labelkit_app;--> statement-breakpoint
GRANT EXECUTE ON FUNCTION public.request_access(text, text, text) TO anon, authenticated;
