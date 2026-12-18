-- EPSILON-281: an upsert can wait past expiry. Lock the bucket before sampling
-- the clock, including when another transaction is creating the first row.
CREATE OR REPLACE FUNCTION app.hit_rate_limit(bucket_key text, max_hits integer, win interval) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = '' AS $$
DECLARE
	t timestamptz;
	opened timestamptz;
	seen integer;
BEGIN
	IF bucket_key IS NULL OR bucket_key = '' OR max_hits IS NULL OR max_hits < 1 OR win IS NULL OR win <= interval '0' THEN
		RAISE EXCEPTION 'invalid rate limit arguments' USING ERRCODE = '22023';
	END IF;

	LOOP
		SELECT window_start, hits INTO opened, seen
		FROM public.request_limits WHERE bucket = bucket_key FOR UPDATE;
		EXIT WHEN FOUND;

		-- The insert owns the new row. Its default timestamp is replaced below.
		-- If another writer won, loop back to lock its row.
		INSERT INTO public.request_limits (bucket, hits) VALUES (bucket_key, 1)
		ON CONFLICT (bucket) DO NOTHING;
		EXIT WHEN FOUND;
	END LOOP;

	t := pg_catalog.clock_timestamp();
	IF opened IS NULL OR opened + win <= t THEN
		opened := t;
		seen := 1;
	ELSE
		seen := seen + 1;
	END IF;
	UPDATE public.request_limits SET window_start = opened, hits = seen WHERE bucket = bucket_key;

	IF seen <= max_hits THEN
		RETURN 0;
	END IF;
	RETURN greatest(1, ceil(extract(epoch FROM (opened + win - t)))::integer);
END
$$;
