# Outbound catalogue notifications

An owner can issue a dedicated `webhooks:manage` key. Each key can see only the subscriptions it created. Revocation disables them. The owner can manage subscriptions across that label. Use a public HTTPS DNS name on port 443. Keep secrets out of the endpoint URL, including its path.

The eight event types and JSON fields are defined in [OpenAPI](openapi.yaml). Track identity uses the release UUID plus disc and position. Notifications carry identifiers, never catalogue content or credentials. A separate read grant is required to fetch records.

## Owner controls

Open API keys and choose Manage webhooks and view deliveries. The latest 100 deliveries show the event type, subscription, UTC creation time, attempt count, state and last HTTP status. A subscription’s displayed endpoint is its current setting and may have changed since delivery.

Send test event queues a signed `webhook.test` with an id and timestamp only. This action is available once a minute per active subscription. It never writes catalogue data. Test events use the same delivery checks and retry policy as other events. Refresh the page to see the result.

## Receiving an event

Verify the lowercase hex HMAC-SHA256 in `X-LabelKit-Signature` with a constant-time comparison. Use the one-time signing secret as UTF-8 bytes. Hash the ASCII seconds from `X-LabelKit-Timestamp`, one literal dot and the original request bytes before parsing JSON. Reject stale timestamps and deduplicate by event ID. A retry signs the same payload with a fresh timestamp. Delivery is at least once and ordering is not guaranteed. Return 2xx once the event is durably accepted.

## Worker operation

Migration 0060 creates a non-login role and installs transactional capture. It does not configure a login or start a scheduler. The finite entry point is `pnpm exec tsx scripts/outbound-worker.ts`. It requires an isolated, session-capable `OUTBOUND_WORKER_DATABASE_URL` whose login may assume only `labelkit_outbound_worker`, and the existing credential key ring in `AUDIOKIT_CREDENTIALS_KEY`. Never use the owner URL. Keep the worker environment private. Without a scheduled worker, events remain queued.

Each invocation processes up to 20 due rows. A 60-second lease permits crash recovery. A failed HTTP status, timeout or resolution failure retries after one minute, doubling until the final attempt near 24 hours. The worker stops at 12 attempts or 24 hours, whichever comes first. The next sweep marks expired rows failed. Disabling, replacing or rotating a subscription invalidates queued work for its prior revision. An already transmitted request cannot be recalled.

The worker checks every resolved address on every attempt, pins the connection to one validated IP and verifies TLS for the original hostname. It never follows redirects. Only the HTTP status is retained from the response. Tests use synthetic inputs and injected transports and require no live endpoint.
