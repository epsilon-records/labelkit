-- Only the owner history projection sees event types. Never grant body or secret reads.
CREATE FUNCTION outbound.history(target uuid) RETURNS TABLE(
 id uuid,subscription_id uuid,created_at timestamptz,event_type text,attempts integer,state text,status_code integer
) LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT d.id,d.subscription_id,d.created_at,d.body::jsonb->>'type',d.attempts,d.state,d.status_code
 FROM outbound.deliveries d JOIN public.orgs o ON o.id=d.org_id
 WHERE d.org_id=target AND o.closed_at IS NULL AND app.has_role(target,ARRAY['owner'])
 ORDER BY d.created_at DESC,d.id DESC LIMIT 100
$$;
--> statement-breakpoint
GRANT SELECT(revision) ON outbound.subscriptions TO labelkit_app;
--> statement-breakpoint
-- No arbitrary payload, endpoint or event name is accepted from a form.
CREATE FUNCTION outbound.queue_test(target uuid,sub uuid,seen uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE event_id uuid := gen_random_uuid();
BEGIN
 IF NOT app.has_role(target,ARRAY['owner']) THEN RETURN false; END IF;
 PERFORM FROM outbound.subscriptions s JOIN public.orgs o ON o.id=s.org_id
 WHERE s.org_id=target AND s.id=sub AND s.revision=seen AND s.enabled AND o.closed_at IS NULL
 FOR UPDATE OF s;
 IF NOT FOUND THEN RETURN false; END IF;
 IF EXISTS(SELECT FROM outbound.deliveries WHERE org_id=target AND subscription_id=sub
    AND created_at>now()-interval '1 minute' AND body::jsonb->>'type'='webhook.test')
 THEN RETURN false; END IF;
 INSERT INTO outbound.deliveries(org_id,subscription_id,revision,body)
 VALUES(target,sub,seen,jsonb_build_object('id',event_id,'type','webhook.test','occurred_at',clock_timestamp())::text);
 INSERT INTO public.audit_log(id,org_id,actor_id,actor_kind,entity,entity_id,action)
 VALUES(gen_random_uuid(),target,app.current_user_id()::text,'user','webhook',sub::text,'webhook_test');
 RETURN true;
END $$;
--> statement-breakpoint
REVOKE ALL ON FUNCTION outbound.history(uuid),outbound.queue_test(uuid,uuid,uuid)
 FROM PUBLIC,anon,authenticated,service_role;
--> statement-breakpoint
GRANT EXECUTE ON FUNCTION outbound.history(uuid),outbound.queue_test(uuid,uuid,uuid) TO labelkit_app;
