SET LOCAL lock_timeout='5s';
--> statement-breakpoint
-- No login or scheduler is provisioned. The worker has no direct table grants.
DO $$ BEGIN
 IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='labelkit_outbound_worker') THEN
  CREATE ROLE labelkit_outbound_worker NOLOGIN NOINHERIT NOBYPASSRLS;
 END IF;
END $$;
--> statement-breakpoint
GRANT labelkit_outbound_worker TO postgres;
--> statement-breakpoint
GRANT USAGE ON SCHEMA outbound TO labelkit_outbound_worker;
--> statement-breakpoint
-- AFTER triggers cover all callers of the shared catalogue writes, including the
-- nested recording insert in addTrack. A rollback also rolls back every delivery.
CREATE FUNCTION outbound.capture() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE
 event_type text := TG_ARGV[0] || CASE TG_OP WHEN 'INSERT' THEN '.created' ELSE '.updated' END;
 payload jsonb;
BEGIN
 IF TG_OP='UPDATE' AND (to_jsonb(OLD)-'updated_at')=(to_jsonb(NEW)-'updated_at') THEN
  RETURN NEW;
 END IF;
 IF NOT EXISTS (SELECT FROM outbound.subscriptions WHERE org_id=NEW.org_id AND enabled
    AND event_type=ANY(events)) THEN RETURN NEW; END IF;
 payload := jsonb_build_object('id',gen_random_uuid(),'type',event_type,'occurred_at',clock_timestamp());
 IF TG_TABLE_NAME='release_tracks' THEN
  -- Tracks have a composite primary key. resource_id is the parent release.
  payload := payload || jsonb_build_object('resource_id',NEW.release_id,'disc',NEW.disc,'position',NEW.position);
 ELSE
  payload := payload || jsonb_build_object('resource_id',NEW.id);
 END IF;
 INSERT INTO outbound.deliveries(org_id,subscription_id,revision,body)
 SELECT s.org_id,s.id,s.revision,payload::text FROM outbound.subscriptions s
 JOIN public.orgs o ON o.id=s.org_id AND o.closed_at IS NULL
 WHERE s.org_id=NEW.org_id AND s.enabled AND event_type=ANY(s.events);
 RETURN NEW;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.capture() FROM PUBLIC;
--> statement-breakpoint
CREATE TRIGGER capture_release AFTER INSERT OR UPDATE ON public.releases
 FOR EACH ROW EXECUTE FUNCTION outbound.capture('release');
--> statement-breakpoint
CREATE TRIGGER capture_track AFTER INSERT OR UPDATE ON public.release_tracks
 FOR EACH ROW EXECUTE FUNCTION outbound.capture('track');
--> statement-breakpoint
CREATE TRIGGER capture_recording AFTER INSERT OR UPDATE ON public.recordings
 FOR EACH ROW EXECUTE FUNCTION outbound.capture('recording');
--> statement-breakpoint
CREATE TRIGGER capture_artist AFTER INSERT OR UPDATE ON public.parties
 FOR EACH ROW EXECUTE FUNCTION outbound.capture('artist');
--> statement-breakpoint
-- Each invocation locks one due row. A crash consumes an attempt. The lease
-- token fences late completions after another worker has reclaimed the row.
CREATE FUNCTION outbound.claim() RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE
 job outbound.deliveries%ROWTYPE;
 sub outbound.subscriptions%ROWTYPE;
 terminal text;
BEGIN
 SELECT * INTO job FROM outbound.deliveries WHERE state IN ('pending','sending')
 AND due_at<=now() ORDER BY due_at,id LIMIT 1 FOR UPDATE SKIP LOCKED;
 IF NOT FOUND THEN RETURN NULL; END IF;
 SELECT s.* INTO sub FROM outbound.subscriptions s JOIN public.orgs o ON o.id=s.org_id
 WHERE s.id=job.subscription_id AND s.org_id=job.org_id AND s.revision=job.revision
 AND s.enabled AND o.closed_at IS NULL;
 IF NOT FOUND THEN terminal := 'cancelled';
 ELSIF job.attempts>=12 OR job.created_at<=now()-interval '24 hours' THEN terminal := 'failed';
 END IF;
 IF terminal IS NOT NULL THEN
  UPDATE outbound.deliveries SET state=terminal,lease=NULL WHERE id=job.id;
  RETURN '{}'::jsonb;
 END IF;
 UPDATE outbound.deliveries SET state='sending',lease=gen_random_uuid(),attempts=attempts+1,
 due_at=now()+interval '60 seconds' WHERE id=job.id RETURNING * INTO job;
 RETURN jsonb_build_object('id',job.id,'lease',job.lease,'org',job.org_id,'subscription',sub.id,
  'endpoint',sub.endpoint,'body',job.body,'sealed',sub.sealed_secret);
END $$;
--> statement-breakpoint
CREATE FUNCTION outbound.current_delivery(target uuid,token uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (SELECT FROM outbound.deliveries d
 JOIN outbound.subscriptions s ON s.id=d.subscription_id AND s.org_id=d.org_id AND s.revision=d.revision
 JOIN public.orgs o ON o.id=d.org_id
 WHERE d.id=target AND d.lease=token AND d.state='sending' AND d.due_at>now()
 AND d.created_at>now()-interval '24 hours' AND s.enabled AND o.closed_at IS NULL)
$$;
--> statement-breakpoint
CREATE FUNCTION outbound.finish(target uuid,token uuid,code integer) RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog AS $$
 UPDATE outbound.deliveries SET status_code=code,lease=NULL,
 state=CASE WHEN code BETWEEN 200 AND 299 THEN 'sent'
  WHEN attempts>=12 OR created_at<=now()-interval '23 hours 59 minutes' THEN 'failed'
  WHEN NOT outbound.current_delivery(target,token) THEN 'cancelled'
  ELSE 'pending' END,
 due_at=least(created_at+interval '23 hours 59 minutes',now()+interval '1 minute'*power(2,attempts-1))
 WHERE id=target AND lease=token AND state='sending' AND due_at>now()
$$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.claim(),outbound.current_delivery(uuid,uuid),outbound.finish(uuid,uuid,integer)
 FROM PUBLIC,anon,authenticated,service_role,labelkit_app;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION outbound.claim(),outbound.current_delivery(uuid,uuid),outbound.finish(uuid,uuid,integer)
 TO labelkit_outbound_worker;
