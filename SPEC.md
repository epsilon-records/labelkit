# LabelKit replacement specification

Baseline `7b95925ffbee2caeb92bf9ad6d6ce6aaf0cfbcc8`, locally tracked `origin/main`. This describes executable behavior at that revision. Deployment, enabled flags, private decision records and provider accounts are unverified. Prefer route handlers, SQL and tests over older roadmap text. The appendices define storage and wire contracts so the implementation can start without this tree.

## Product boundaries

ERMS is one tenant. A human belongs to organisations (called labels in the UI). An organisation can itself contain multiple catalogue labels. Its members maintain releases, recordings, credits, works, ownership and consent, import distributor metadata, verify audio, order analyses and export data. Preserve the web app and its bearer API for existing clients even though desktop documentation calls the web catalogue retired. Desktop has independent identifiers and local accounts of sales, contracts and files. Only explicit online actions use hosted services. The Rust distribution library supports private simulation. Do not promise store delivery, automated payments, cross-device catalogue sync, remote contract identity, licensing or production availability. Never populate the catalogue with demonstration data.

## Web entry and authority

Use a responsive SvelteKit SSR shell with enhanced native forms. Keep bold display headings, heavy outlined controls, accent tags, visible focus, mobile navigation, labelled fields, keyboard operation and a live region for pending work. Use metric units, day-first European dates and 24-hour time for people. Preserve ISO strings for machines. Render zero counts and empty lists, restrict controls by role and keep submitted values with field errors. Require explicit confirmation for removals. Protect forms with same-origin checks, nonce CSP, frame restrictions, HSTS, referrer and permissions policies. Return only a short error reference for unexpected errors and log the matching reference server-side. Private pages are noindex. Evidence in `src/hooks.server.ts`, `src/app.css`, `src/routes/+layout.svelte`, `tests/e2e` and `netlify.toml`.

1. Anonymous visitors see the marketing page at / on neutral hosts, sign-in on branded roots, and public /docs, /privacy, /terms, /brand-icon, /login and /signup. Protect other pages by default. Keep machine handlers, the API and auth callbacks separate. POST email to /login for Supabase OTP, return 400 for malformed email, 429 for global throttling, 503 for retryable transport failure without status and otherwise show the same sent state even for unknown accounts. /signup permits account creation only with SIGNUP_ENABLED, otherwise 403. Share database windows of five per address and twenty per client per hour. Surface 429 with wait rounded up to seconds, minutes or hours. Handle SQLSTATE LK429 across wrapped errors.
2. GET /auth/callback?code=… exchanges PKCE code. GET /auth/confirm?token_hash=…&type=invite also accepts magiclink and email types via verifyOtp. Redirect 303 to /?signed-in or /login?link=invalid, keeping explicit queries so Netlify cannot propagate credentials. Resolve authenticated identity and current membership on the server. /signup/label collects trimmed name (1–120 characters) and lowercase slug (1–40 alphanumerics or internal hyphens) for a first label only on neutral hosts with both signup and DB creation switches open. Provision owner atomically. Use POST /org with orgId to switch memberships (403 unless a member, then set HttpOnly Lax erms_org for one year and redirect 303 home, default to oldest current membership) and POST /logout to leave. Branding takes precedence over saved org choice. First use of each membership requires /onboarding. POST orgId, reject changed active org with 409, stamp once, redirect home or for owner next=import to /import.
3. With LABEL_SESSIONS enabled, /go/[host] and /auth/handoff?t=… trade a single-use ticket bound to user, organisation and active host within 60 seconds. Use random 43-character base64url tokens and store SHA-256 only. Use host-only __Host-lk_label, Secure, HttpOnly, SameSite=Lax, path /. Expire after seven idle days or thirty total days, touching at most once per minute. Recheck membership, revocation and host. On these hosts ignore Supabase cookies. Drop invalid cookies, retain them on DB failure but serve signed out. Pin every scoped transaction. See `src/lib/server/label-session.ts` and `src/lib/server/label-host.ts`.
4. The dashboard identifies role and organisation and shows counts for releases, recordings, artists, credits pending approval and missing lengths. Link to catalogue lists, search and permitted management screens. Closed labels go to /org/closed with switching and recovery exceptions.

### Access matrix and transactions

All five roles have catalog:read. Add the following scopes from `src/lib/server/rbac.ts`.

| Role            | Additional scopes                                                   |
| --------------- | ------------------------------------------------------------------- |
| viewer          | None                                                                |
| agent           | catalog:write, processing:request, narrowed per token               |
| catalog_manager | catalog:write, processing:request, metadata:approve, assets:approve |
| rights_admin    | rights:read, rights:write, consent:write, agreements:read           |
| owner           | All above and roles:manage                                          |

Use UUIDv7 for app-generated identifiers where applicable. In each locals.db transaction set local role labelkit_app and request.jwt.claim.sub to the actor UUID. If pinned, set app.pinned_org to the canonical UUID. Use postgres-js with prepare disabled. Qualify reads by org even when the actor has several memberships. Enforce RLS through app.is_member and app.has_role, deny other organisations under a pin, enforce same-org composite references, and deny direct access to private tables. Keep privileged lookups and restricted service runners isolated from ordinary routes. Protect PostgREST too. Commit each audited mutation and its actor, entity, action and before/after record atomically. Roll back missing audits. Keep audit history append-only except controlled purge. Lock rows before comparing previous values, reject stale edits and skip no-op writes. Verify with `src/lib/server/db/scoped.ts`, `src/lib/server/db/owner-access.test.ts`, `scripts/rls-cases.mjs` and `src/lib/server/tenancy.test.ts`.

### Administration

- /members shows human roles and onboarding. Owner actions invite, role and remove. Authorize before sending. Allow 20 invitations per org per 24 hours. Admin Auth requires SUPABASE_SECRET_KEY for invites only. Create and mail a new account, reuse existing or pending accounts silently without rewriting shared metadata. Keep responses neutral and audit without email. Never assign agent manually. Membership identity is immutable and even concurrent changes must leave an owner.
- Optional POST /api/auth/send-email verifies Supabase webhook signatures before lookup through labelkit_auth_email. Use the inviting org for invitations and membership-based Epsilon or LabelKit sender selection otherwise. Send via Resend, send change notices to the old address, reject unknown actions, bad signatures and refused sends. Return hook errors with error.http_code and error.message. Never log addresses or tokens. With labelkit-branded-auth-email use inviting org or active redirect host, sanitized display name then name then LabelKit. Unavailable branding falls back to baseline rules. Missing or unreadable dedicated sender uses LabelKit domain under branded name. No sender provisioning UI. Disabling the hook restores Supabase SMTP.
- /org/branding edits display name, accent and icon. For an unused domain show TXT _labelkit-verify.<domain> containing labelkit-verify=<token> and CNAME labelkit.netlify.app or apex A 75.2.60.5. Verify TXT, add Netlify alias/TLS and Supabase HTTPS callback allowlist before activation. Leave pending on missing config. Remove old registrations on replacement or removal.
- Optional /org/billing uses epsilon-billing bearer admin GET /v1/admin/labels/{org}/plan. Validate label_plan.erms_org_id. Free and label plans have recording, human seat and monthly AudioKit job caps. Serialize count and write with per-org per-limit advisory transaction locks. Count jobs from UTC month start. Disabled, exempt or unreachable limits fail open. Upgrade and manage redirect to billing checkout and portal.
- /org/export/catalog returns JSON with format labelkit-catalogue-export, version 1, exportedAt ISO, label {id,name}, tables {labels,parties,recordings,releases,releaseTracks,credits,compositions,recordingCompositions,compositionWriters,agreements,rightsShares,consents,masters,analysis} as arrays. Omit private object locations. Download individual ready files at /org/export/masters/{masterId}. Owners type the label name at /org/close after cancelling renewal. Allow export and reopening for 30 days. Daily worker POST /api/internal/purge-orgs revokes billing client, removes R2 prefix orgs/{id}/ then purges tenant including audit. Stop on failure and resume next run. Do not purge masters without storage. External deletions may already have occurred.

Evidence in `src/lib/server/org.ts`, `README.md`, `src/lib/server/plans.ts`, `src/lib/server/export.ts`, `src/routes/org`, `src/lib/server/request-limits.ts` and `drizzle/0027_close_and_purge.sql`.

## Catalogue workflows

Treat nested page actions as form POSTs with ?/action. Appendix C specifies create payloads and read projections. Keep lists and detail links scoped. /search?q= uses accent-insensitive case-folded word prefixes (all terms), plus separator-insensitive identifier prefixes from four characters with exact matches first. Return at most 25 per type.

- Use /artists/new and /artists/{id} to create and rename parties. /releases/new creates the product under a catalogue label. /releases/{id}/edit saves metadata with the previous updatedAt ISO timestamp required verbatim and manages ordered credits (addCredit, removeCredit, approveCredit). Keep pending distinct from approved. /releases/{id}/tracks/new places an existing recording or creates and places a new one atomically. Disc and position are positive signed 32-bit integers, unique together within the release. A recording can appear on multiple releases. /recordings/new and /recordings/{id} handle recording details, credits, composition links, masters and analysis.
- Preserve leading zeros. Validate UPC-A or EAN-13 by weighting digits right-to-left before the check digit alternately 3 and 1 and taking the complement modulo ten. Import can remove a zero indicator from GTIN-14 and treat zero-prefixed UPC and its short form as one identity. Strip whitespace and hyphens from ISRC, uppercase, require two letters, three alphanumerics and seven digits. AI use omission preserves current data, empty clears to undeclared. Allow none, partly or all. Deduplicate parts in vocals, instruments, post_production order only for partly or all. Never translate undeclared to none.
- Release detail links failed checks to their fixes. Require date, genre, approved main artist and at least one track, each with positive duration, approved main artist, ready master and worldwide master ownership. Hidden ownership is unknown and cannot pass. Show country-only gaps explicitly. This check is separate from ERN preflight.
- Propose a different release title with reason up to 1000 characters. /inbox lists pending changes with before/after, reason and risk. Only signed-in human metadata approvers with catalogue write can POST /inbox?/decide with id and decision accepted or rejected. Lock pending proposal. For acceptance require supported title change, lock release and match stored xmin version and previous title, revalidate full form, update and audit both together. Stale or unsupported changes remain unapplied and may be rejected. Record reviewer and time. Only one concurrent decision succeeds.
- /compositions and detail support title, optional ISWC, recording links and writers with partyId, role and share totalling 100% for nonempty sets. Strip spaces, dots and hyphens, uppercase ISWC, require T plus ten digits with check digit complement of one plus the first nine digits weighted 1 through 9 modulo ten. /rights shows coverage and claim assigns missing worldwide masters to the chosen label. setMaster and setPublishing replace a recording master or composition publishing group under lock. Territory WW or two uppercase letters. At most 50 unique holders, each a label or party with optional agreement. Positive decimal percentages with up to four fractional digits must total exactly 1,000,000 ten-thousandths of a percent for nonempty groups. Empty clears.
- /rights/agreements creates records with label, counterparty, kind, title, dates and status. /rights/consents grants or revokes by party and purpose with optional recording, agreement, dates and notes. Restrict sensitive rows to rights admins and owners. app.authorize records reasons and basis. Require complete worldwide masters and some label control. Stem separation and mastering need active consent if control is partial. Voice and generation need main artists and consent from each. Active means unrevoked, granted by today and unexpired through today, recording-specific or blanket from a main artist on that recording. A matching withdrawal supersedes older grants and blocks stems and mastering even with full control until that artist grants again. Keep withdrawals irreversible. Voice and generation grants require a current active worldwide agreement with the artist signed by today, checked again at authorisation. Record master_incomplete, not_controlled, no_main_artist and consent_missing where applicable.
- /import?/preview takes format=ern and file (UTF-8 XML ERN 4.3 or 4.3.2 or ZIP, 4,000,000 bytes, 100 entries, 5 MiB expanded budget). Reject duplicate XML filenames, non-XML payloads and empty archives. Bound parsing to 20000 elements, depth 32, 1000 findings and 500000 bytes of findings. Map Single, EP, Album and Compilation to lowercase product types, MainArtist and FeaturedArtist to main and featured, Remixer, Producer, Composer, MixingEngineer and MasteringEngineer to remixer, producer, composer, mixer and mastering. Resolve party and resource references before placing tracks. Show counts, warnings, unsupported metadata, rights, territories and deals. Errors block with 422. /import?/apply rechecks orgId, file sha256, ERN fingerprint and plan limits. Match parties by lowercase trimmed NFC with collapsed whitespace. Match release by GTIN, recording by ISRC and placement by disc/position. Conflict with another recording rolls back batch. Never infer ownership. Legacy SymphonicMS CSV accepts file or csv, 5 MiB, 20,000 rows and 2,000 characters per field. Required headers in order of reference follow.

```csv
Label Name,Catalog #,UPC,Release Name,Release Version,Release Artist,Release Date,Release Genre,Release Subgenre,Track,ISRC,Song Name,Mix Version,Primary Artists,Featuring Artists,Remixers,Track Length,Song Genre,Song Subgenre
```

Owner /releases/{id}/ern collects senderDpid, recipientDpid, territoryScope and dealScope (optional scopes up to 2000 characters each). Read one scoped snapshot, report all gaps, preserve ordered discs, approved credits, work identifiers and millisecond durations. Unsupported commercial terms or rights block. Current web schema lacks required language, recording type, warnings and confirmed display text. Expect findings. POST /ern/download under that release repeats preflight and returns 422 without XML or a no-store application/xml TestMessage named not-for-delivery-{id}.xml.

Evidence in `src/lib/server/catalog-create.ts`, `src/lib/server/proposals.ts`, `src/lib/server/release-readiness.ts`, `src/lib/server/rights.ts`, `src/lib/server/import`, `src/routes/import/+page.server.ts` and `docs/ddex/generator.md`.

## Media and processing

### Web masters

Use same-origin JSON under /recordings/{id}/masters for humans with catalog:write. Validate twice. Keep all storage private, permit browser PUT with signed headers via CORS and expose ETag. Generate orgs/{orgId}/recordings/{recordingId}/masters/{masterId}.wav internally.

1. POST `{"fileName":"master.wav","size":104857601,"contentType":"audio/wav"}`. Allow 1–255 character trimmed .wav name ignoring case, 1 byte to 4 GiB, empty MIME or audio/wav, audio/x-wav, audio/wave, audio/vnd.wave. Limit ten open slots under org lock including desktop, then 429. Return masterId, mode single, url and headers including If-None-Match * through 100 MiB. Above that return mode multipart, partSize 67108864 and partCount rounded up (2 here).
2. POST /{masterId}/parts with partNumbers array of 1–16 one-based numbers for 15-minute PUT URLs. Hash while uploading. POST /{masterId}/complete with lowercase 64-hex sha256 and for multipart parts of {partNumber,etag}. Assemble and HEAD. On lost completion response recover from matching assembled size. Reject wrong size. Mark verifying, show Checking and keep claimed_sha256 separate.
3. Every minute POST /api/internal/verify-masters leases up to five for 20 minutes. Fan out signed GETs to background workers with 12-minute read deadline. Stream size, SHA-256 and first 12 bytes back to route. Accept only current lease with matching size, RIFF/WAVE and hash. Mark ready and audit upload_verified or reject, delete and audit upload_reject. Retry failed result posts up to three times. Reclaim expired leases. Failed reads back off 2, 4, 8, 16 minutes. Reject on fifth failure or confirmed NoSuchKey. Never trust a late result.
4. POST /{masterId}/abort cancels pending uploads. DELETE /{masterId} requires JSON removalConfirmed equal to yes or returns 400. Abort pending multipart and remove object and row with audit. Manual verifier body {sweepOrgId} considers up to ten unreferenced pending uploads idle 24 hours since creation or last signing. Keep uncertain objects for recovery. Never run sweep on schedule.

### AudioKit

GET /recordings/{id}/audiokit returns {jobs}. Same-origin POST with masterId, operation and optional params returns 201 {jobId,status:"queued",operation}. Require matching ready master (409 for nonready). Page runAnalysis selects newest ready, disables duplicate starts per card, announces Starting… and shows stored results, failures and rerun. GET /recordings/{id}/analysis/audio redirects 302 to a signed 900-second preview URL, 404 if absent and 503 without storage. Reads never enqueue.

Only stems requires a processing decision. At queue time call app.authorize for stem_separation and require an allowed decision with withdrawn explicitly false, otherwise return 403. Persist the decision ID. Before each dispatch including retries, lock matching grants and verify the same organisation, recording, purpose and unchanged processing basis. Cancel invalid jobs with authorization_invalid. Send authorization {decision_id,purpose} and hold locks through submission. Withdrawal cancels affected queued and submitted jobs locally, including before the first POST. Keep canceled jobs terminal across late webhooks and reconcile pending provider cancellation with the original client. See `drizzle/0055_consent_enforcement.sql` and `src/lib/server/audiokit-jobs.ts`.

For withdrawn work, check the cancellation audit and match the original client, local ID, provider ID and operation before remote cancellation. Skip locked rows. Record changes in the blocking reason as withdrawal_blocked. Never resubmit to recover a missing provider ID. A matching signed terminal event can resolve a lost response. Record withdrawal_reconciled on terminal confirmation without importing results. Seek provider evidence if the outcome stays unknown. Preserve outputs and record voice_cleanup_blocked for potential uses. Neither a vocals stem nor a catalogue date proves voice identity or release status for an exact output version. See `docs/audiokit-withdrawal.md`.

Use a stub locally or the separate AudioKit contract. POST /org/audiokit-client takes owner form action=issue or rotate and returns 201 without plaintext credentials. Billing issues and rotates via POST /v1/admin/label-clients and /rotate under that collection, GET or DELETE by client UUID. Bind erms_org_id, client_id and sync_state, handle 201/202. Seal api_key and webhook_secret with AES-256-GCM and associated data erms:audiokit:{orgId}:{clientId}:{field}. Ring is comma-separated id:base64 entries of 32 bytes each, first seals, all open. Store v1.keyId.iv.tag.ciphertext with base64url binary fields. Reseal before retiring a key.

- Published Netlify schedules POST /api/audiokit/worker each minute and /api/audiokit/reconcile every 15 minutes. Use WORKER_SECRET bearer and same-origin Origin for workers including internal maintenance. Guard preview calls against production. Claim conditionally, prevent stale attempts overwriting newer results, allow up to five submissions at least 60 seconds apart. Bound HTTP and body to 20 seconds, batch to 25 seconds with five reserved for persistence. Defer when insufficient time. Require active per-org client before signing. Keep original client and job ID for retries. Treat ambiguous timeouts or conflicts as unresolved. Never create another billable job as a probe.
- Provider bearer GET /v1/capabilities, POST /v1/jobs, GET /v1/jobs/{provider_job_id}, POST its /cancel. Job JSON includes job_id (local ID), operation, input with HTTPS url and sha256, params, named outputs with signed URLs and headers when required, webhook {url} and optional authorization. Sign input for one hour. Write outputs below orgs/{orgId}/recordings/{recordingId}/audiokit/{jobId}/{name}. Support probe, loudness, waveform, tempo, key, fingerprint, analyze, tags, preview, transcode, normalize and stems. Transcode and normalize require parameters. Audio transformations target audio and stems targets vocals, drums, bass, other. Keep awaiting_credit, queued and running distinct from final succeeded, failed, canceled and refused.
- POST /api/audiokit/webhook/{client_id} requires X-Signature t=<unix seconds>,v1=<lowercase hex HMAC-SHA256 of timestamp dot raw body>. Compare constant time with 300-second absolute tolerance. Validate {event_id UUID,type,created_at ISO,data Job}, type equals `job.{data.status}`. Match original org/client/job/provider, deduplicate event ID transactionally, retain terminal result and provenance. Return 200 {received:true} with duplicate:true on replay, 400 on signature, schema or provider mismatch, 404 for missing job. Map refused to local failed. Unqualified webhook returns 404. Reconcile missed events by polling.

Evidence in `src/lib/server/masters.ts`, `src/lib/server/master-verify.ts`, `netlify/functions`, `src/lib/server/audio/contract.ts`, `src/lib/server/audiokit-jobs.ts` and `src/lib/server/audiokit-webhook.ts`. Exact provider operation schemas and drift checks require the matching AudioKit openapi.yaml.

## External catalogue clients

Serve the final appendix unchanged at /v1/openapi.yaml. api.labelkit.co serves only /v1/* and a JSON index at / with name LabelKit API, version v1, openapi URL and auth guidance. Other paths and /v1 on production UI hosts return 404 `{"error":{"code":"not_found","message":"Not found."}}`. Allow loopback and LabelKit Netlify previews. No session cookies for API access.

Owners create and revoke up to ten live keys per org at /org/api-keys. Show once, use lk_ followed by eight lowercase alphanumerics, underscore and 43 base64url characters from 32 random bytes. Store SHA-256 and public prefix. One agent membership per key, removed on revocation. Allow catalog:read and processing:request. Require a dedicated new owner-authorised integration credential for catalog:write. Require Authorization Bearer. For example GET /v1/search?q=%20 returns 400. POST /v1/artists with display_name from a real credit and Idempotency-Key returns 201. Replay equivalent JSON per actor and route returns original response. Changed JSON conflicts with 409. Normalize release UUID case for track receipts. Require application/json object up to 65536 bytes, reject unknown fields and restrict Idempotency-Key to 1–200 ASCII characters from 0x21 through 0x7e. Recursively sort object keys by localeCompare, preserve array order and SHA-256 the JSON.stringify result. Lock org, actor, route and key before checking and inserting response in the write transaction. List by ascending UUID strictly after cursor, default 50, fetch one extra to determine next_cursor. Empty page is `{"data":[],"next_cursor":null}`.

CLI `labelkit auth`, `releases list`, `recordings list` (optional --limit 1–200 and --after ID), either plural noun with get ID, and search QUERY read over HTTPS. Use release create, recording create, artist create or track add RELEASE_ID with --file FILE and optional `--idempotency-key`. Send once. --json pretty prints stdout. Errors on stderr, exit 0 success, 1 config/API/transport, 2 usage. For the URL and API key, prefer command-line options (`--url`, `--api-key`), then environment variables (LABELKIT_URL, LABELKIT_API_KEY), then JSON fields (url, apiKey) from --config or LABELKIT_CONFIG. Default API origin as above.

MCP labelkit-co uses stdio, LABELKIT_API_KEY checked at startup, LABELKIT_API_URL override with HTTPS or localhost HTTP. Expose read tools search_catalog, list_releases, get_release, list_recordings, get_recording and get_recording_analysis with corresponding query, cursor and ID arguments. Evidence in `packages/cli/README.md`, `packages/mcp/README.md`, `src/lib/server/api-host.ts` and `src/lib/server/api-keys.ts`.

## Desktop

Build the Svelte/Tauri Rust desktop as a local-first catalogue. Use the OS keychain for Supabase sessions, request OTP by normalized email and verify six digits. Retain cached session offline, refresh online, remove on definitive invalid refresh or logout. Create account requests access via public.request_access(email,name,label), one pending per case-insensitive email and 30 requests per hour globally. Return neutral result. Approval and invitation are manual. The Supabase endpoint and publishable client identifier are compiled in at baseline. Supply an authorized project equivalent.

### Local catalogue and assets

- Open catalogue.db under the co.labelkit.desktop app data directory. Enable SQLite foreign keys, migrate by user_version. Track changes and author. Import with Command-I or dropped XML. Preview ERN 4.3/4.3.2 before commit. Select default then non-territorial then first variant. Preserve display artist text, warnings, languages, recording types, copyright lines and original date. Resolve ISO hours, minutes and seconds to milliseconds, skip existing releases and recordings, report unrepresented deals and rights. Search with /, list with Command-L, arrows select, Enter edits, Enter or blur commits and Escape reverts. Use DD-MM-YYYY. Create a release, edit label DPID, metadata, credits and tracks. Option-arrow reorders, Backspace removes a placement while retaining recording.
- Keep absolute paths and SHA-256. Match WAV by ISRC filename or single file to selected track. Reject empty audio. Check stereo, bit depth (16/24-bit integer accepted, 32-bit float warning, other depths error), sample rate (44100, 48000, 88200, 96000, 176400, 192000 Hz), integrated LUFS, true peak above −0.1 dBTP, clipping at absolute sample 0.999969 and edge silence over 2000 ms at threshold 0.001. Validate RGB square JPEG/PNG 3000–10000 px and up to 50,000,000 bytes. Display findings and cover dimensions.
- Before stores links to missing metadata, media and terms where editable. Include original date, label DPID, release and recording ℗ and © details, territories, deal start and streaming/download selection. Command-E exports ERN 4.3.2 TestMessage for validation using namespace http://ddex.net/xml/ern/432 and AVS version 12. Map streaming to SubscriptionModel and AdvertisementSupportedModel with OnDemandStream and NonInteractiveStream, download to PayAsYouGoModel with PermanentDownload. No live delivery.
- Upload masters and cover requires explicit release-specific destination. Persist transfers.db with transfers(id PK,user,org,release,asset,job,status,cancel=0,revision=0), unique user/org/release/asset. Resume signed-in queue after restart with saved hashes, paths and receipts. Changed files require cancellation and reattachment. Cancel after outstanding calls return.
- POST Supabase desktop-upload with user bearer and {org,id,release,owner,format,bytes,digest,action,part?,tags?}. Lowercase UUIDs, WAV/JPEG/PNG, 1 to 4294967296 bytes and lowercase SHA-256. start allocates, part signs one 8 MiB part for 900 seconds, finish passes ordered ETags, verify streams assembled object checking format header, size and digest, cancel stops. Response {status,url?}. Retry interrupted verification independently. Object key orgs/{org}/desktop/{release}/{owner}/{id}.{lowercase format}. Authenticate, pin org and require active owner or catalog_manager. Track pending, verifying, ready, rejected, cancelled, expired in app.desktop_uploads keyed by org_id/id with actor, release_id, owner_id, format, bytes, digest, upload_id and touched timestamp. Sweep 24-hour stale transfers on starts. Maintain R2 orphan multipart lifecycle. Edge large-file limits need operational verification.

### Local royalties

Map distributor CSV columns manually and retain profile per source, delimiter from separators outside quotes, decimal point or comma, per-row or file currency. Preview then refuse repeated file SHA-256. Use signed 64-bit millionths, round input half away from zero at six places. Validate grouped thousands, reject scientific notation and ambiguous typed amounts. Invert distributor fee as net times 1000000 divided by (1000000 minus fee ppm), round half away from zero. Match UPC or absent UPC by ISRC, earliest release if several. Rematch unresolved lines after imports.

Manage payees, mod-97 validated IBANs, release splits in ppm totalling at most 100%, advances, expenses and adjustments. Advances and expenses debit. Close a period atomically once. Count unstated reports ending through period end including late matches, aggregate net by release, currency and store, floor each store share independently to micros and retain residue for label. Leave unmatched sums pending. Snapshot lines and splits for PDF statements with opening, earnings, charges and closing by payee and currency. Never recompute historical reports from current rates. Only remove unstated reports or removable open entries. Post corrections next period.

Prepare one open payout per currency from latest stated balance less subsequent payments in whole cents at or above minimum. Allow discard before approval. Require usable IBAN and spreadsheet-safe text and recheck due amounts. Atomically claim approval once and book negative payments. Save CSV with name,iban,amount,currency,reference. Re-export without booking again. No funds transfer.

### Owner contracts

Require unexpired local session and explicit contract_owners(label_id,user_id) grant provisioned separately by trusted administrator. Recheck each command. Protect files with OS permissions. One history per release. Accept plain text and Markdown headings 1–3, substitute double-brace fields once literally (label, title, upc, artist, catalog_number, rate, advance, currency, term_months, territory). Percentages up to four decimals, advances six, comma or point without grouping, three uppercase currency letters, whole months and territory codes or Worldwide. Preview then explicitly save template, snapshot, rendered text, terms, actor, UTC time and digest. Discard unsaved edits on exit. Reopen latest. Drafts and signatures alone do not change royalties.

Sign in person under owner session. Each distinct self-declared signer reviews latest unchanged version and earlier signatures, checks consent and confirms. Cancel discards review. Reject stale digest, unsupported characters and over 200 pages. New versions start unsigned. Record local UTC, installation UUID from contract-installation and cumulative PDF bytes and SHA-256 per signature. Export through selected signature to new file. Verify selected PDF up to 32 MiB by digest and exact bytes. Trust depends on local DB integrity. No independent signer authentication.

A local owner can permanently approve the latest signed version for a chosen catalogue payee. Verify the signature history, payee ID, net shares before and after, currency, territory and dates against the reviewed terms. Never infer the payee from a name. Commit approval and audit together without booking a payment. Require zero advance, positive rate, total at most 100%, a start after the last closed period and no overlap on the release. End exclusively on the same calendar day after the signed number of months. Reject missing anniversaries.

During the term replace only that payee’s manual share. Check original report dates even for late matches. Reject boundary crossings, currency mismatches and missing or excluded countries for restricted terms. Keep incompatible rematches unresolved. Apply per-store flooring including negative corrections and retain terms and content and PDF hashes with statements. Preserve existing statements during the period table rename. Use the upgraded client for royalties thereafter.

### Promote

Use Supabase PostgREST and Vault. Members read accounts and posts. Only owner or catalogue manager drafts and approves, isolate tokens to service role. promote-connect POST returns one-use OAuth URL valid ten minutes. Callback checks authorization again. Store media under org prefix in promote-media. For local campaigns require unique exact matching label name. Reset on switch. Require release title, artist, date and hash-matching artwork and WAV up to 256 MB each. Use duration-checked AudioKit waveform or local peaks. Choose 15–30 seconds maximizing squared peak sum. Capture with fades and artwork in real time foreground WebKit MP4 720×1280 and square JPEG. Reject duration error over 0.5 seconds. Preview, edit seeded caption and optional link. Suggest 18:00 local at release date −7, 0 and +7 days. Upload selected draft only.

Use promote_save_post, promote_approve_reviewed_post with original updated_at under lock, and promote_cancel_post. Editing approved resets draft. Freeze approved media. Every minute promote-publish claims by token for up to 60 seconds, skips closed orgs. Approved becomes publishing then published. Retry before acceptance after 5 then 30 minutes, fail after three interrupted runs. Save pending_ref immediately and poll every two minutes up to 30 minutes. Never blindly resend after uncertain final TikTok part or Instagram publish (mark sent: before call). Fail disconnected accounts' queued posts. Require Instagram professional account, JPEG for stills and hour-long signed fetch. TikTok video FILE_UPLOAD private until audited. Platform credentials, scopes and reviews external.

Evidence in `desktop/README.md`, `desktop/core/src`, `desktop/src-tauri/src`, `desktop/uploads/src/lib.rs`, `supabase/functions`, `docs/promote.md` and `drizzle/0053_desktop_uploads.sql`.

### Private distribution simulation

Separate Rust crate, no installed HTTP routes. Use disposable isolated PostgreSQL with delivery schema, tenant pin and fake partner. Retain OwnerPage server-side per session/release, render HTML only, consume original form pairs including duplicates with current cookie and trusted time. Discard on restart or stale facts. Review files, approve immutable version, separately confirm enqueue. Cancelling enqueue preserves approval. Delivery carries tenant_id, release_id, version, action, stores, ern_xml and assets. FIFO per release, increasing new/update versions. Rejection frees version. Safe retry delays double from 60 s capped at six hours, eight attempts then manual retry same submission. Resolve uncertainty independently. Poll by tenant and reference. First terminal store report wins, newest job determines status. Update and takedown target latest simulated live stores after unresolved work clears. Reading status never polls. See `server/TEST_HOST.md`, `server/schema.sql`, `server/versions.sql`, `server/src/queue.rs`.

## Build, operate and recover

### Clean-room sequence

1. Scaffold a pnpm 10.28.0 workspace with root, packages/cli, packages/mcp and desktop. Use Node 22.15+ on 22 or 23.5+, Svelte 5 runes, SvelteKit 3, Vite, TypeScript, Netlify adapter, Zod, Drizzle ORM and postgres-js. Add Supabase SSR/Auth, S3 signing (aws4fetch), XML builder/parser, CSV and bounded ZIP support. Use Vitest, Svelte check, ESLint, Prettier, Playwright and Storybook. Preserve exact dependency resolutions from pnpm-lock.yaml and separate Rust locks for reproducible builds.
2. Build the public relations below on PostgreSQL 17 with Supabase roles, Auth, unaccent and Vault. Implement tenant policies, audit, member and key functions, rate limits, atomic receipts, plan locks and privileged transitions before exposing any endpoint. Include private settings for label creation, pending access requests, OAuth nonces and metrics aggregates. Never expose the owner connection to clients.
3. Build authentication, host routing, permissions and SSR first, then catalogue validation and audit transactions shared by forms, import and REST. Add readers, search and clients against the embedded API. Verify denial and replay before connecting real storage.
4. Implement uploads, verification, jobs and callbacks against isolated test doubles. Add optional integrations separately. Build offline desktop core and migrations before the Tauri command bridge and Svelte UI. Add explicit online commands last. Keep simulated distribution separate.
5. For the source build run pnpm install, copy .env.example to local .env, supply publishable configuration for sign-in, then pnpm build and pnpm preview. For local DB use Docker, Supabase CLI 3.1.0-beta.26 or later, supabase start, pnpm db:migrate, pnpm db:pgversion, pnpm dev. Build checks required configuration even offline. Avoid production URLs for tests.
6. Run pnpm check, pnpm lint, pnpm test. The tests clone local Supabase template databases with all migrations. No fallback DB. Run pnpm test:rls and pnpm test:rls:rest only against disposable stacks (fixture writes). Install Playwright Chromium for pnpm test:e2e and pnpm test:storybook. Supply AUDIOKIT_OPENAPI for drift and checksum-pinned external DDEX schema files per `docs/ddex/schema-lock.json`. Build CLI and MCP with pnpm --filter ./packages/cli build and pnpm --filter labelkit-co build.
7. In desktop use Rust, SQLite and Tauri with platform WebView. Linux requires libwebkit2gtk-4.1-dev, libappindicator3-dev, librsvg2-dev, patchelf and libssl-dev. Run pnpm check, cargo fmt --all --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace, pnpm tauri dev and pnpm tauri build. Apple silicon CI produces a DMG. Source docs describe unsigned Mac builds. In server run cargo test --locked. For disposable simulation use QUEUE_TEST_URL and QUEUE_TEST_BROWSER with cargo test --locked --features test-host --test durable -- --ignored.

### Runtime inputs

Names only. Keep private settings server-side. Supply only the groups enabled for the deployment. See `src/env.ts`, `supabase/functions/_shared/config.ts`, `package.json` and `README.md`.

- Core DATABASE_URL, PUBLIC_SUPABASE_URL, PUBLIC_SUPABASE_PUBLISHABLE_KEY. Optional SIGNUP_ENABLED, LABEL_SESSIONS, SUPABASE_SECRET_KEY, SEND_EMAIL_HOOK_SECRET, RESEND_KEY_EPSILON, RESEND_KEY_LABELKIT, AUTH_EMAIL_EPSILON_ORG_ID.
- Domain automation NETLIFY_API_TOKEN, NETLIFY_SITE_ID, SUPABASE_ACCESS_TOKEN, SUPABASE_PROJECT_REF. Netlify runtime URL and SITE_NAME. Workers WORKER_SECRET. Private storage R2_ACCOUNT_ID, R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY, R2_MASTERS_BUCKET.
- AUDIO_PROVIDER, AUDIOKIT_BASE_URL, AUDIOKIT_CREDENTIALS_KEY, AUDIOKIT_BILLING_URL, LABEL_CLIENTS_ADMIN_TOKEN, PLANS_ENABLED, PLAN_LIMITS_EXEMPT_ORG_IDS.
- Edge SUPABASE_URL, SUPABASE_PUBLISHABLE_KEY or SUPABASE_ANON_KEY, SUPABASE_SECRET_KEY or SUPABASE_SERVICE_ROLE_KEY, UPLOAD_DATABASE_URL (restricted login assuming labelkit_app), PROMOTE_INSTAGRAM_CLIENT_ID, PROMOTE_INSTAGRAM_CLIENT_SECRET, PROMOTE_TIKTOK_CLIENT_KEY, PROMOTE_TIKTOK_CLIENT_SECRET, PROMOTE_TIKTOK_AUDITED, PROMOTE_STATE_SECRET, PROMOTE_CRON_SECRET.
- SENTRY_DSN, PUBLIC_SENTRY_DSN, UPTIME_PROBE_EXTRA_URLS, UPTIME_PROBE_MONITOR_SLUG, POSTHOG_HOST, POSTHOG_PROJECT_API_KEY, POSTHOG_PERSONAL_API_KEY, PUBLIC_CLOUDFLARE_WEB_ANALYTICS_TOKEN, APP_METRICS_ENABLED, PUBLIC_APP_METRICS_ENABLED. Gate public analytics separately. Disabled-by-default anonymous POST /api/app-metrics accepts only the two exact HTTPS origins labelkit.co and erms.epsilonrecords.com and flat unique keys like `{"v":1,"route":"catalog_home","metric":"client_navigation_ms","ms":250}`. Also support document_mount_ms. Use integer 0–60000, first strictly higher boundary among 100,250,500,1000,2500,5000,10000,60001, aggregate daily without identifiers, cap at 2000 accepted observations across replicas per UTC day and retain current day plus seven previous days. Prune via /api/internal/app-metrics-prune at 00:10 UTC.
- Test only TEST_DATABASE_URL (local), AUDIOKIT_OPENAPI and disposable queue settings above.

### Migration and rollback

Production workflow `.github/workflows/migrate.yml` runs on main or manual dispatch. Generate new changes with pnpm db:generate then pnpm db:check. Preserve ordered drizzle journal through 0055 and SQL hashes, run db:drift --warn, db:migrate then db:drift via pnpm. Runtime pooler uses port 6543. Netlify runs pnpm build and publishes build with scheduled functions. Provision Edge functions separately after schema and storage policies. Verify redirects, RLS, DNS and callback origins before enabling traffic.

No universal down migration is provided. Recommended recovery procedure for a replacement is to snapshot DB, Auth, Vault, seal ring, storage and ledgers before migration. Keep existing identifiers and object keys. Revert app to a compatible artifact and disable incompatible workers or flags first. Prefer forward SQL correction. For incompatible state rehearse restoring coordinated snapshots in isolation and reconcile accepted jobs, posts and payouts before resuming. Never replay external effects blindly. Back up desktop SQLite files with consistent journals, contract-installation and referenced originals before opening a newer version. Export JSON alone cannot restore credentials, history or media.

Exact originals needed for byte parity include historical Drizzle journal and custom SQL functions, package locks, static assets, desktop fonts in `desktop/core/assets/fonts`, design tokens, PDF renderer and recorded signing bytes. External inputs include distributor files, legitimate catalogue data, private Auth state, provider schemas, account approvals and DNS. Historical migration hashes, pixel snapshots and full provider emulation remain source-dependent. No production deployment or clean-room rebuild is established by this specification.

## Deterministic acceptance and parity checklist

Use isolated test transactions, a frozen clock and authorised fixtures. Keep them out of runtime seed data.

- [ ] Anonymous GET /login on the API host returns the JSON 404 above. Missing callback code redirects to /login?link=invalid. A consumed handoff fails on replay and a different host cannot redeem it.
- [ ] With two memberships and a pin to A, a B row is invisible and a cross-org FK insertion fails. Demoting the only owner fails. The sixth sign-in for one address within the hour is limited.
- [ ] GET /v1/releases?limit=1 with no releases returns 200 with data=[] and next_cursor=null. Read-only key cannot create. Replay one valid create twice with the same receipt and observe one entity and identical 201s. Change one field and expect 409.
- [ ] Normalize a 12-digit validated UPC and its zero-prefixed twin to one import identity. Duration 06:16 gives 376000 ms. A second recording in a taken slot prevents the entire batch. Rejected proposal leaves title unchanged. Change any release field after proposal and acceptance must fail.
- [ ] Shares 33.3333 and 66.6667 pass. Replace the second with 66.6666 and retain old rows. Country-only ownership fails worldwide coverage. Hidden ownership yields unknown. An undeclared AI field stays null.
- [ ] Withdraw a required grant after queueing stems. Verify cancellation before submission and rejection of a new request. Repeat after submission and verify a late success cannot restore the job.
- [ ] Exactly 104857600 bytes gives single PUT. One byte more gives two parts. Wrong digest never becomes ready. Stale lease result cannot override a new lease. Webhook at clock minus 301 seconds fails. Duplicate valid event has one effect.
- [ ] Desktop detach track retains recording. After transfer restart resume only current account. A modified PDF fails verification. Revoking contract grant blocks the next owner command without deleting history.
- [ ] Signing alone leaves splits unchanged. Approve a future term and reject a report crossing its start. Verify a later draft cannot change approved terms.
- [ ] For two separate stores each earning 3 micros and a 50% split, payee earns 2 micros and label keeps 4. A closed report cannot be removed. Exporting an approved payout twice changes the ledger only once.
- [ ] After campaign review, change updated_at before approval and expect rejection. On uncertain final publish do not send again. Simulated store rejection frees a rejected submission version only when rejected by partner. Enqueue cancellation preserves approved version.
- [ ] With metrics active 250 ms enters bucket 3. Duplicate JSON keys fail. Rehearse restore and compare per-tenant counts, ready master digests, statement balances and contract PDFs before cutover.

## Appendix A · PostgreSQL catalogue

Derived from `drizzle/meta/0055_snapshot.json`. Each line gives field:type, ? nullable, * primary, = default. PK and U mark compound primary and unique keys. Arrows specify foreign keys and deletion action. Preserve additional policy and trigger invariants described above. Custom SQL migrations take precedence over generated metadata.

```text
actor_kind = user | agent | system
agreement_kind = recording | license | publishing | remix | distribution | other
agreement_status = draft | active | expired | terminated
audiokit_job_status = queued | submitted | succeeded | failed | canceled
credit_role = main | featured | remixer | producer | writer | composer | mixer | mastering
audiokit_label_client_status = pending | active | draining | revoked
master_status = pending | verifying | ready | rejected | aborted
party_kind = person | group | unknown
processing_purpose = analysis | transcode | stem_separation | mastering | voice | generation
promote_kind = reel | image | video
promote_platform = instagram | tiktok
promote_status = draft | approved | publishing | published | failed | canceled
proposal_risk = low | sensitive
proposal_status = pending | accepted | rejected
release_type = single | ep | album | compilation
right_type = master | publishing
role = owner | catalog_manager | rights_admin | viewer | agent
writer_role = composer | lyricist | composer_lyricist | arranger

agreements
  id:uuid* org_id:uuid label_id:uuid counterparty_id:uuid kind:agreement_kind title:text status:agreement_status='draft' signed_on:date? starts_on:date? ends_on:date? territory:text='WW' document_path:text? document_sha256:text? notes:text? created_at:timestamp with time zone=now() updated_at:timestamp with time zone=now()
  U org_id,id
  org_id -> orgs(id) no action
  org_id,label_id -> labels(org_id,id) no action
  org_id,counterparty_id -> parties(org_id,id) no action
  CHECK "agreements"."territory" ~ '^(WW|[A-Z]{2})$'
  CHECK "agreements"."ends_on" IS NULL OR "agreements"."starts_on" IS NULL OR "agreements"."ends_on" >= "agreements"."starts_on"
  CHECK ("agreements"."document_path" IS NULL) = ("agreements"."document_sha256" IS NULL) AND ("agreements"."document_sha256" IS NULL OR "agreements"."document_sha256" ~ '^[0-9a-f]{64}$')

api_create_requests
  org_id:uuid actor_id:uuid route:text key:text fingerprint:text response:jsonb created_at:timestamp with time zone=now()
  PK org_id,actor_id,route,key
  org_id -> orgs(id) cascade

api_keys
  id:uuid* org_id:uuid actor_id:uuid name:text prefix:text key_sha256:text scopes:text[] created_by:uuid created_at:timestamp with time zone=now() last_used_at:timestamp with time zone? revoked_at:timestamp with time zone?
  U actor_id
  U prefix
  U key_sha256
  org_id -> orgs(id) cascade
  CHECK length("api_keys"."name") BETWEEN 1 AND 60
  CHECK "api_keys"."prefix" ~ '^[a-z0-9]{8}$'
  CHECK "api_keys"."key_sha256" ~ '^[0-9a-f]{64}$'
  CHECK "api_keys"."scopes" <@ ARRAY['catalog:read','catalog:write','processing:request','integration:create']::text[] AND cardinality("api_keys"."scopes") > 0

audiokit_jobs
  id:uuid* org_id:uuid recording_id:uuid master_id:uuid operation:text params:jsonb? provider_job_id:uuid? client_id:uuid? status:audiokit_job_status='queued' result:jsonb? error:jsonb? provenance:jsonb? authorization_id:uuid? requested_by:text requested_at:timestamp with time zone=now() submitted_at:timestamp with time zone? finished_at:timestamp with time zone? attempts:integer=0 last_attempt_at:timestamp with time zone?
  org_id -> orgs(id) no action
  client_id -> audiokit_label_clients(client_id) no action
  org_id,recording_id -> recordings(org_id,id) no action
  master_id -> masters(id) no action
  org_id,authorization_id -> authorization_decisions(org_id,id) no action
  CHECK "audiokit_jobs"."status" IN ('queued', 'failed', 'canceled') OR ("audiokit_jobs"."provider_job_id" IS NOT NULL AND "audiokit_jobs"."submitted_at" IS NOT NULL)
  CHECK "audiokit_jobs"."status" NOT IN ('succeeded', 'failed', 'canceled') OR "audiokit_jobs"."finished_at" IS NOT NULL
  CHECK "audiokit_jobs"."status" <> 'succeeded' OR "audiokit_jobs"."result" IS NOT NULL
  CHECK "audiokit_jobs"."status" <> 'failed' OR "audiokit_jobs"."error" IS NOT NULL

audiokit_label_clients
  id:uuid* org_id:uuid client_id:uuid api_key_sealed:text? webhook_secret_sealed:text? key_prefix:text? status:audiokit_label_client_status sync_state:text created_at:timestamp with time zone=now() revoked_at:timestamp with time zone?
  U client_id
  U org_id "audiokit_label_clients"."status" = 'active'
  U org_id "audiokit_label_clients"."status" = 'pending'
  org_id -> orgs(id) no action
  CHECK ("audiokit_label_clients"."status" = 'revoked') = ("audiokit_label_clients"."api_key_sealed" IS NULL) AND ("audiokit_label_clients"."status" = 'revoked') = ("audiokit_label_clients"."webhook_secret_sealed" IS NULL)

audit_log
  id:uuid* org_id:uuid actor_id:text actor_kind:actor_kind entity:text entity_id:text action:text before:jsonb? after:jsonb? at:timestamp with time zone=now()
  org_id -> orgs(id) no action

authorization_decisions
  id:uuid* org_id:uuid recording_id:uuid purpose:processing_purpose allowed:boolean reasons:jsonb basis:jsonb actor_id:text actor_kind:actor_kind decided_at:timestamp with time zone=now()
  U org_id,id
  org_id -> orgs(id) no action
  org_id,recording_id -> recordings(org_id,id) cascade

composition_writers
  id:uuid* org_id:uuid composition_id:uuid party_id:uuid role:writer_role share:numeric(7, 4)
  U composition_id,party_id,role
  org_id -> orgs(id) no action
  org_id,composition_id -> compositions(org_id,id) cascade
  org_id,party_id -> parties(org_id,id) no action
  CHECK "composition_writers"."share" > 0 AND "composition_writers"."share" <= 100

compositions
  id:uuid* org_id:uuid title:text iswc:text? created_at:timestamp with time zone=now() updated_at:timestamp with time zone=now()
  U org_id,id
  U org_id,iswc
  org_id -> orgs(id) no action
  CHECK "compositions"."iswc" IS NULL OR "compositions"."iswc" ~ '^T[0-9]{10}$'

consents
  id:uuid* org_id:uuid party_id:uuid purpose:processing_purpose recording_id:uuid? agreement_id:uuid? granted_on:date expires_on:date? revoked_at:timestamp with time zone? notes:text? created_at:timestamp with time zone=now()
  org_id -> orgs(id) no action
  org_id,party_id -> parties(org_id,id) no action
  org_id,recording_id -> recordings(org_id,id) cascade
  org_id,agreement_id -> agreements(org_id,id) no action
  CHECK "consents"."expires_on" IS NULL OR "consents"."expires_on" >= "consents"."granted_on"

credits
  id:uuid* org_id:uuid recording_id:uuid? release_id:uuid? party_id:uuid role:credit_role position:integer=0 source:text approved_at:timestamp with time zone? approved_by:text?
  U recording_id,party_id,role
  U release_id,party_id,role
  org_id -> orgs(id) no action
  org_id,recording_id -> recordings(org_id,id) cascade
  org_id,release_id -> releases(org_id,id) cascade
  org_id,party_id -> parties(org_id,id) no action
  CHECK "credits"."position" >= 0
  CHECK ("credits"."recording_id" IS NULL) <> ("credits"."release_id" IS NULL)

import_runs
  id:uuid* org_id:uuid source:text file_name:text file_sha256:text actor_id:text summary:jsonb created_at:timestamp with time zone=now()
  org_id -> orgs(id) no action
  CHECK "import_runs"."file_sha256" ~ '^[0-9a-f]{64}$'

label_handoffs
  ticket_hash:text* user_id:uuid org_id:uuid host:text created_at:timestamp with time zone=now() expires_at:timestamp with time zone used_at:timestamp with time zone?
  org_id -> orgs(id) cascade
  CHECK "label_handoffs"."ticket_hash" ~ '^[0-9a-f]{64}$'
  CHECK "label_handoffs"."host" ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'

label_sessions
  id_hash:text* user_id:uuid org_id:uuid host:text created_at:timestamp with time zone=now() last_used_at:timestamp with time zone=now() expires_at:timestamp with time zone revoked_at:timestamp with time zone?
  org_id -> orgs(id) cascade
  CHECK "label_sessions"."id_hash" ~ '^[0-9a-f]{64}$'
  CHECK "label_sessions"."host" ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'

labels
  id:uuid* org_id:uuid name:text created_at:timestamp with time zone=now()
  U org_id,id
  U org_id,name
  org_id -> orgs(id) no action

masters
  id:uuid* org_id:uuid recording_id:uuid object_key:text format:text='wav' size_bytes:bigint sha256:text? claimed_sha256:text? verify_token:uuid? verify_started_at:timestamp with time zone? verify_attempts:integer=0 file_name:text status:master_status='pending' upload_id:text? uploaded_by:text created_at:timestamp with time zone=now() completed_at:timestamp with time zone?
  U object_key
  org_id -> orgs(id) no action
  org_id,recording_id -> recordings(org_id,id) no action
  CHECK "masters"."object_key" = 'orgs/' || "masters"."org_id"::text || '/recordings/' || "masters"."recording_id"::text || '/masters/' || "masters"."id"::text || '.wav'
  CHECK "masters"."format" = 'wav'
  CHECK "masters"."size_bytes" > 0
  CHECK "masters"."sha256" IS NULL OR "masters"."sha256" ~ '^[0-9a-f]{64}$'
  CHECK "masters"."claimed_sha256" IS NULL OR "masters"."claimed_sha256" ~ '^[0-9a-f]{64}$'
  CHECK "masters"."status"::text <> 'verifying' OR "masters"."claimed_sha256" IS NOT NULL
  CHECK "masters"."status" <> 'ready' OR ("masters"."sha256" IS NOT NULL AND "masters"."completed_at" IS NOT NULL)

memberships
  org_id:uuid user_id:uuid role:role created_at:timestamp with time zone=now() onboarded_at:timestamp with time zone?
  PK org_id,user_id
  org_id -> orgs(id) cascade

org_auth_senders
  org_id:uuid* domain:text resend_key_sealed:text created_at:timestamp with time zone=now()
  U domain
  org_id -> orgs(id) cascade
  CHECK "org_auth_senders"."domain" ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'

org_invitations
  id:uuid*=gen_random_uuid() org_id:uuid user_id:uuid role:role invited_by:uuid created_at:timestamp with time zone=now()
  U org_id,user_id
  org_id -> orgs(id) cascade
  CHECK "org_invitations"."role" <> 'agent'

orgs
  id:uuid* name:text slug:text created_at:timestamp with time zone=now() display_name:text? accent_color:text? custom_domain:text? favicon_png:text? domain_requested:text? domain_token:text? domain_status:text? domain_error:text? domain_retired:text[]='{}'::text[] domain_provisioning:boolean=False closed_at:timestamp with time zone? purge_after:timestamp with time zone?
  U slug
  U custom_domain
  CHECK ("orgs"."closed_at" IS NULL) = ("orgs"."purge_after" IS NULL)
  CHECK "orgs"."display_name" IS NULL OR length("orgs"."display_name") BETWEEN 1 AND 60
  CHECK "orgs"."accent_color" IS NULL OR "orgs"."accent_color" ~ '^#[0-9a-f]{6}$'
  CHECK "orgs"."favicon_png" IS NULL OR ("orgs"."favicon_png" LIKE 'iVBORw0KGgo%' AND length("orgs"."favicon_png") <= 44000)
  CHECK "orgs"."domain_requested" IS NULL OR "orgs"."domain_requested" ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'
  CHECK "orgs"."domain_status" IS NULL OR "orgs"."domain_status" IN ('awaiting_dns', 'active', 'failed')
  CHECK "orgs"."custom_domain" IS NULL OR "orgs"."custom_domain" ~ '^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$'

parties
  id:uuid* org_id:uuid kind:party_kind='unknown' display_name:text match_key:text created_at:timestamp with time zone=now()
  U org_id,id
  U org_id,match_key
  org_id -> orgs(id) no action

promote_accounts
  id:uuid*=gen_random_uuid() org_id:uuid platform:promote_platform external_id:text handle:text connected:boolean=True token_expires_at:timestamp with time zone? connected_by:uuid connected_at:timestamp with time zone=now()
  U org_id,platform,external_id
  org_id -> orgs(id) cascade

promote_posts
  id:uuid*=gen_random_uuid() org_id:uuid account_id:uuid kind:promote_kind caption:text='' media_path:text release_ref:text? scheduled_at:timestamp with time zone status:promote_status='draft' attempts:integer=0 last_error:text? platform_post_id:text? permalink:text? created_by:uuid created_at:timestamp with time zone=now() updated_at:timestamp with time zone=now() approved_by:uuid? approved_at:timestamp with time zone? claimed_at:timestamp with time zone? claim_token:uuid? pending_ref:text? pending_since:timestamp with time zone? published_at:timestamp with time zone?
  org_id -> orgs(id) cascade
  account_id -> promote_accounts(id) cascade
  CHECK char_length("promote_posts"."caption") <= 2200
  CHECK ("promote_posts"."status" = 'draft' AND "promote_posts"."approved_at" IS NULL AND "promote_posts"."approved_by" IS NULL) OR ("promote_posts"."status" <> 'draft' AND "promote_posts"."status" <> 'canceled' AND "promote_posts"."approved_at" IS NOT NULL AND "promote_posts"."approved_by" IS NOT NULL) OR "promote_posts"."status" = 'canceled'

promote_tokens
  account_id:uuid* secret_id:uuid revision:integer=1 updated_at:timestamp with time zone=now()
  account_id -> promote_accounts(id) cascade

proposed_changes
  id:uuid* org_id:uuid entity:text entity_id:text before:jsonb after:jsonb target_version:text? risk:proposal_risk status:proposal_status='pending' proposed_by:text proposed_by_kind:actor_kind reason:text? created_at:timestamp with time zone=now() decided_by:uuid? decided_at:timestamp with time zone?
  org_id -> orgs(id) cascade
  CHECK ("proposed_changes"."status" = 'pending' AND "proposed_changes"."decided_at" IS NULL AND "proposed_changes"."decided_by" IS NULL) OR ("proposed_changes"."status" <> 'pending' AND "proposed_changes"."decided_at" IS NOT NULL AND "proposed_changes"."decided_by" IS NOT NULL)
  CHECK jsonb_typeof("proposed_changes"."before") = 'object' AND jsonb_typeof("proposed_changes"."after") = 'object'

recording_compositions
  org_id:uuid recording_id:uuid composition_id:uuid
  PK recording_id,composition_id
  org_id -> orgs(id) no action
  org_id,recording_id -> recordings(org_id,id) cascade
  org_id,composition_id -> compositions(org_id,id) cascade

recordings
  id:uuid* org_id:uuid isrc:text title:text version_title:text? duration_ms:integer? genre:text? subgenre:text? ai_use:text? ai_use_parts:text[]='{}'::text[] created_at:timestamp with time zone=now() updated_at:timestamp with time zone=now()
  U org_id,id
  U org_id,isrc
  org_id -> orgs(id) no action
  CHECK "recordings"."isrc" ~ '^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$'
  CHECK "recordings"."duration_ms" IS NULL OR "recordings"."duration_ms" > 0
  CHECK "recordings"."ai_use" IS NULL OR "recordings"."ai_use" IN ('none', 'partly', 'all')
  CHECK "recordings"."ai_use_parts" <@ ARRAY['vocals', 'instruments', 'post_production']::text[]
				AND (COALESCE("recordings"."ai_use" IN ('partly', 'all'), false) OR cardinality("recordings"."ai_use_parts") = 0)

release_tracks
  org_id:uuid release_id:uuid recording_id:uuid disc:integer=1 position:integer
  PK release_id,disc,position
  org_id -> orgs(id) no action
  org_id,release_id -> releases(org_id,id) cascade
  org_id,recording_id -> recordings(org_id,id) no action
  CHECK "release_tracks"."position" > 0 AND "release_tracks"."disc" > 0

releases
  id:uuid* org_id:uuid label_id:uuid upc:text catalog_number:text? title:text version_title:text? type:release_type release_date:date? genre:text? subgenre:text? created_at:timestamp with time zone=now() updated_at:timestamp with time zone=now()
  U org_id,id
  U org_id,upc
  org_id -> orgs(id) no action
  org_id,label_id -> labels(org_id,id) no action
  CHECK "releases"."upc" ~ '^[0-9]{12,13}$'

request_limits
  bucket:text* window_start:timestamp with time zone=now() hits:integer
  CHECK "request_limits"."hits" > 0

rights_shares
  id:uuid* org_id:uuid right:right_type recording_id:uuid? composition_id:uuid? holder_label_id:uuid? holder_party_id:uuid? territory:text='WW' share:numeric(7, 4) agreement_id:uuid? created_at:timestamp with time zone=now()
  org_id -> orgs(id) no action
  org_id,recording_id -> recordings(org_id,id) cascade
  org_id,composition_id -> compositions(org_id,id) cascade
  org_id,holder_label_id -> labels(org_id,id) no action
  org_id,holder_party_id -> parties(org_id,id) no action
  org_id,agreement_id -> agreements(org_id,id) no action
  CHECK ("rights_shares"."right" = 'master' AND "rights_shares"."recording_id" IS NOT NULL AND "rights_shares"."composition_id" IS NULL) OR ("rights_shares"."right" = 'publishing' AND "rights_shares"."composition_id" IS NOT NULL AND "rights_shares"."recording_id" IS NULL)
  CHECK ("rights_shares"."holder_label_id" IS NULL) <> ("rights_shares"."holder_party_id" IS NULL)
  CHECK "rights_shares"."share" > 0 AND "rights_shares"."share" <= 100
  CHECK "rights_shares"."territory" ~ '^(WW|[A-Z]{2})$'

webhook_events
  event_id:uuid* event_type:text job_id:uuid received_at:timestamp with time zone=now()
  job_id -> audiokit_jobs(id) no action
```

## Appendix B · SQLite catalogue

Execute each numbered step once in sequence and advance user_version transactionally. Definitions from `desktop/core/src/db.rs`, `desktop/core/src/royalties.rs`, `desktop/core/src/contracts.rs`, `desktop/core/src/contracts/signing.rs` and `desktop/core/src/contracts/approval.rs`.

```sql
-- Step 1
CREATE TABLE labels (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    ddex_party_id TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE parties (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    match_key TEXT NOT NULL UNIQUE,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE recordings (
    id TEXT PRIMARY KEY,
    isrc TEXT NOT NULL UNIQUE CHECK (isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    title TEXT NOT NULL,
    version_title TEXT,
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms > 0),
    genre TEXT,
    subgenre TEXT,
    ai_use TEXT CHECK (ai_use IS NULL OR ai_use IN ('none', 'partly', 'all')),
    recording_type TEXT,
    parental_warning TEXT,
    display_artist_name TEXT,
    metadata_language TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE releases (
    id TEXT PRIMARY KEY,
    label_id TEXT NOT NULL REFERENCES labels(id),
    upc TEXT NOT NULL UNIQUE CHECK (length(upc) IN (12, 13) AND upc NOT GLOB '*[^0-9]*'),
    catalog_number TEXT,
    title TEXT NOT NULL,
    version_title TEXT,
    release_type TEXT NOT NULL CHECK (release_type IN ('single', 'ep', 'album', 'compilation')),
    release_date TEXT,
    original_release_date TEXT,
    genre TEXT,
    subgenre TEXT,
    parental_warning TEXT,
    display_artist_name TEXT,
    metadata_language TEXT,
    p_line_year INTEGER,
    p_line_text TEXT,
    c_line_year INTEGER,
    c_line_text TEXT,
    locked_at TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE INDEX releases_date_idx ON releases(release_date);
CREATE TABLE release_tracks (
    release_id TEXT NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    recording_id TEXT NOT NULL REFERENCES recordings(id),
    disc INTEGER NOT NULL CHECK (disc > 0),
    position INTEGER NOT NULL CHECK (position > 0),
    PRIMARY KEY (release_id, disc, position)
);
CREATE INDEX release_tracks_recording_idx ON release_tracks(recording_id);
CREATE TABLE credits (
    id TEXT PRIMARY KEY,
    recording_id TEXT REFERENCES recordings(id) ON DELETE CASCADE,
    release_id TEXT REFERENCES releases(id) ON DELETE CASCADE,
    party_id TEXT NOT NULL REFERENCES parties(id),
    role TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    approved INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    CHECK ((recording_id IS NULL) <> (release_id IS NULL))
);
CREATE UNIQUE INDEX credits_recording_key ON credits(recording_id, party_id, role) WHERE recording_id IS NOT NULL;
CREATE UNIQUE INDEX credits_release_key ON credits(release_id, party_id, role) WHERE release_id IS NOT NULL;
CREATE TABLE assets (
    id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL CHECK (owner_kind IN ('recording', 'release')),
    owner_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('master', 'artwork')),
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    report TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    author TEXT NOT NULL,
    UNIQUE (owner_kind, owner_id, kind)
);
CREATE TABLE changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    author TEXT NOT NULL,
    table_name TEXT NOT NULL,
    row_id TEXT NOT NULL,
    op TEXT NOT NULL,
    detail TEXT
);
-- Step 2
CREATE TABLE report_profiles (
    source TEXT PRIMARY KEY,
    mapping TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE royalty_periods (
    id TEXT PRIMARY KEY,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL UNIQUE,
    closed_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE sales_reports (
    id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    file_name TEXT NOT NULL,
    sha256 TEXT NOT NULL UNIQUE,
    period_start TEXT NOT NULL,
    period_end TEXT NOT NULL,
    row_count INTEGER NOT NULL,
    unmatched INTEGER NOT NULL,
    royalty_period_id TEXT REFERENCES royalty_periods(id),
    imported_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE sales (
    id INTEGER PRIMARY KEY,
    report_id TEXT NOT NULL REFERENCES sales_reports(id) ON DELETE CASCADE,
    isrc TEXT,
    upc TEXT,
    release_id TEXT REFERENCES releases(id),
    recording_id TEXT REFERENCES recordings(id),
    store TEXT NOT NULL,
    territory TEXT,
    units INTEGER NOT NULL,
    net_micros INTEGER NOT NULL,
    currency TEXT NOT NULL,
    -- The period the sale was counted in. A row that matches no release stays uncounted until
    -- it does, so it can still reach its payees in a later period.
    royalty_period_id TEXT REFERENCES royalty_periods(id)
);
CREATE INDEX sales_report_idx ON sales(report_id);
CREATE INDEX sales_release_idx ON sales(release_id);
CREATE TABLE payees (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    email TEXT,
    iban TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE TABLE royalty_splits (
    release_id TEXT NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    share_ppm INTEGER NOT NULL CHECK (share_ppm > 0 AND share_ppm <= 1000000),
    contract_id TEXT,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    PRIMARY KEY (release_id, payee_id)
);
CREATE TABLE statements (
    id TEXT PRIMARY KEY,
    royalty_period_id TEXT NOT NULL REFERENCES royalty_periods(id),
    payee_id TEXT NOT NULL REFERENCES payees(id),
    currency TEXT NOT NULL,
    opening_micros INTEGER NOT NULL,
    earned_micros INTEGER NOT NULL,
    charged_micros INTEGER NOT NULL,
    paid_micros INTEGER NOT NULL,
    closing_micros INTEGER NOT NULL,
    issued_at TEXT NOT NULL,
    author TEXT NOT NULL,
    UNIQUE (royalty_period_id, payee_id, currency)
);
CREATE TABLE ledger (
    id TEXT PRIMARY KEY,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    release_id TEXT REFERENCES releases(id),
    kind TEXT NOT NULL CHECK (kind IN ('royalty', 'advance', 'expense', 'payment', 'adjustment')),
    amount_micros INTEGER NOT NULL,
    currency TEXT NOT NULL,
    statement_id TEXT REFERENCES statements(id),
    note TEXT,
    on_date TEXT NOT NULL,
    at TEXT NOT NULL,
    author TEXT NOT NULL
);
CREATE INDEX ledger_payee_idx ON ledger(payee_id, currency);
-- What a royalty ledger entry was made of when its period closed, per store, so an issued
-- statement never changes when a split changes later.
CREATE TABLE royalty_lines (
    ledger_id TEXT NOT NULL REFERENCES ledger(id),
    store TEXT NOT NULL,
    units INTEGER NOT NULL,
    net_micros INTEGER NOT NULL,
    share_ppm INTEGER NOT NULL,
    amount_micros INTEGER NOT NULL,
    PRIMARY KEY (ledger_id, store)
);
CREATE TABLE payout_runs (
    id TEXT PRIMARY KEY,
    currency TEXT NOT NULL,
    minimum_micros INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    approved_at TEXT,
    approved_by TEXT,
    -- The payment file written on approval, kept so it can be saved again.
    payment_file TEXT,
    author TEXT NOT NULL
);
CREATE UNIQUE INDEX payout_runs_one_open ON payout_runs(currency) WHERE approved_at IS NULL;
CREATE TABLE payout_items (
    run_id TEXT NOT NULL REFERENCES payout_runs(id) ON DELETE CASCADE,
    payee_id TEXT NOT NULL REFERENCES payees(id),
    amount_micros INTEGER NOT NULL CHECK (amount_micros > 0),
    PRIMARY KEY (run_id, payee_id)
);
-- Step 3
ALTER TABLE recordings ADD COLUMN p_line_year INTEGER;
ALTER TABLE recordings ADD COLUMN p_line_text TEXT;
ALTER TABLE recordings ADD COLUMN c_line_year INTEGER;
ALTER TABLE recordings ADD COLUMN c_line_text TEXT;
ALTER TABLE releases ADD COLUMN deal_territories TEXT;
ALTER TABLE releases ADD COLUMN deal_start_date TEXT;
ALTER TABLE releases ADD COLUMN deal_commercial_models TEXT;
ALTER TABLE assets ADD COLUMN width INTEGER;
ALTER TABLE assets ADD COLUMN height INTEGER;
ALTER TABLE assets ADD COLUMN format TEXT;
UPDATE assets SET
    width = json_extract(report, '$.width'),
    height = json_extract(report, '$.height'),
    format = json_extract(report, '$.format')
WHERE json_valid(report);
-- Step 4
ALTER TABLE sales ADD COLUMN gross_micros INTEGER;
ALTER TABLE sales ADD COLUMN fee_ppm INTEGER CHECK (fee_ppm BETWEEN 0 AND 999999);
ALTER TABLE royalty_lines ADD COLUMN gross_micros INTEGER;
ALTER TABLE royalty_lines ADD COLUMN derived_rows INTEGER;
ALTER TABLE royalty_lines ADD COLUMN sale_count INTEGER;
ALTER TABLE royalty_lines ADD COLUMN release_title TEXT;
ALTER TABLE royalty_lines ADD COLUMN release_upc TEXT;
-- Step 5
-- Local administrator grants only. No first-reader ownership.
CREATE TABLE contract_owners (
    label_id TEXT NOT NULL REFERENCES labels(id),
    user_id TEXT NOT NULL,
    PRIMARY KEY (label_id, user_id)
) STRICT;
CREATE UNIQUE INDEX releases_label_id_id ON releases(label_id, id);
CREATE TABLE contract_drafts (
    id TEXT PRIMARY KEY,
    label_id TEXT NOT NULL,
    release_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    rate_ppm INTEGER NOT NULL CHECK (rate_ppm BETWEEN 0 AND 1000000),
    advance_micros INTEGER NOT NULL CHECK (advance_micros >= 0),
    currency TEXT NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    term_months INTEGER NOT NULL CHECK (term_months > 0),
    territory TEXT NOT NULL,
    snapshot TEXT NOT NULL CHECK (json_valid(snapshot)),
    digest TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    author TEXT NOT NULL,
    FOREIGN KEY (label_id, release_id) REFERENCES releases(label_id, id),
    UNIQUE (label_id, release_id, version)
) STRICT;
CREATE TRIGGER contract_append BEFORE INSERT ON contract_drafts
WHEN NEW.version <> (SELECT COALESCE(MAX(version),0)+1 FROM contract_drafts
    WHERE label_id=NEW.label_id AND release_id=NEW.release_id)
    OR EXISTS (SELECT 1 FROM contract_drafts WHERE id=NEW.id)
BEGIN SELECT RAISE(ABORT,'Expected next draft version'); END;
CREATE TRIGGER contract_no_edit BEFORE UPDATE ON contract_drafts
BEGIN SELECT RAISE(ABORT,'Immutable draft'); END;
CREATE TRIGGER contract_no_delete BEFORE DELETE ON contract_drafts
BEGIN SELECT RAISE(ABORT,'Immutable draft'); END;
-- Step 6
CREATE TABLE contract_signatures (
    draft TEXT NOT NULL REFERENCES contract_drafts(id),
    sequence INTEGER NOT NULL,
    declared_name TEXT NOT NULL,
    account TEXT NOT NULL,
    device TEXT NOT NULL,
    signed_at TEXT NOT NULL,
    content_digest TEXT NOT NULL,
    pdf_digest TEXT NOT NULL,
    pdf BLOB NOT NULL,
    PRIMARY KEY (draft, sequence),
    UNIQUE (draft, declared_name)
) STRICT;
CREATE TRIGGER signature_append BEFORE INSERT ON contract_signatures
WHEN NEW.sequence <> (SELECT count(*)+1 FROM contract_signatures WHERE draft=NEW.draft)
 OR EXISTS (SELECT 1 FROM contract_signatures WHERE draft=NEW.draft AND declared_name=NEW.declared_name)
 OR NOT EXISTS (SELECT 1 FROM contract_drafts d JOIN contract_owners o USING(label_id)
 WHERE d.id=NEW.draft AND d.digest=NEW.content_digest AND o.user_id=NEW.account
 AND NOT EXISTS (SELECT 1 FROM contract_drafts n WHERE n.release_id=d.release_id
 AND n.label_id=d.label_id AND n.version>d.version))
BEGIN SELECT RAISE(ABORT,'Invalid signature'); END;
CREATE TRIGGER signature_no_edit BEFORE UPDATE ON contract_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;
CREATE TRIGGER signature_no_delete BEFORE DELETE ON contract_signatures
BEGIN SELECT RAISE(ABORT,'Immutable signature'); END;

-- Step 7
CREATE TABLE royalty_approvals (
 draft TEXT PRIMARY KEY REFERENCES contract_drafts(id),
 release_id TEXT NOT NULL REFERENCES releases(id),
 payee_id TEXT NOT NULL REFERENCES payees(id),
 review TEXT NOT NULL CHECK(json_valid(review)),
 approved_at TEXT NOT NULL
) STRICT;
CREATE INDEX approval_release ON royalty_approvals(release_id);
CREATE TRIGGER approval_insert BEFORE INSERT ON royalty_approvals
WHEN EXISTS(SELECT 1 FROM royalty_approvals WHERE draft=NEW.draft)
 OR NOT EXISTS(SELECT 1 FROM contract_drafts d JOIN contract_owners o USING(label_id)
 JOIN contract_signatures s ON s.draft=d.id WHERE d.id=NEW.draft AND d.release_id=NEW.release_id
 AND o.user_id=json_extract(NEW.review,'$.owner') AND s.pdf_digest=json_extract(NEW.review,'$.pdf'))
BEGIN SELECT RAISE(ABORT,'Invalid royalty approval'); END;
CREATE TRIGGER approval_no_edit BEFORE UPDATE ON royalty_approvals
BEGIN SELECT RAISE(ABORT,'Immutable royalty approval'); END;
CREATE TRIGGER approval_no_delete BEFORE DELETE ON royalty_approvals
BEGIN SELECT RAISE(ABORT,'Immutable royalty approval'); END;
ALTER TABLE ledger ADD COLUMN approved_terms TEXT;

-- Step 8
ALTER TABLE royalty_periods RENAME TO statement_periods;
CREATE INDEX sales_period_idx ON sales(royalty_period_id);
CREATE INDEX changes_row_idx ON changes(table_name, row_id);
```

## Appendix C · Public HTTP contract

The fenced YAML is the portable OpenAPI 3.1 contract from `docs/openapi.yaml`. Validate routes and response bodies against it as in `src/lib/server/api/openapi.test.ts` and `src/lib/server/api/v1.db.test.ts`.

<!-- prettier-ignore -->
```yaml
openapi: 3.1.0
info:
  title: LabelKit API
  version: 1.0.0
  description: |
    Read a label's catalogue. Authenticate with an API key from the API page in LabelKit,
    sent as `Authorization: Bearer lk_…`. A key belongs to one label and sees only that
    label. Errors answer `{"error": {"code", "message"}}`. Lists page by id: pass the
    previous page's `next_cursor` as `after`. Every read operation needs the `catalog:read` scope.
    Create endpoints require `catalog:write`. A label owner must issue a new dedicated key per trusted
    integration. Legacy write keys cannot create or replay receipts. Optional `Idempotency-Key` receipts are scoped to one key actor and route. Repeating
    the same JSON returns the original 201 response; a different JSON body with that key returns 409.
    The release id in a track route matches in any letter case, so a retry may change its case.
servers:
  - url: https://api.labelkit.co
security:
  - apiKey: []
paths:
  /v1/openapi.yaml:
    get:
      summary: This OpenAPI document
      description: The public contract. No key needed.
      operationId: getOpenapi
      security: []
      responses:
        '200':
          description: The OpenAPI document.
          content:
            application/yaml:
              schema:
                type: string
  /v1/search:
    get:
      summary: Search the catalogue
      description: |
        Releases, recordings and artists matching `q`, best match first, at most 25 of each.
        Every word of `q` must match the start of a word, accents and case ignored, so
        `vex ra` finds `Vexo Rand`. An ISRC, UPC or catalogue number of at least 4 characters
        also matches by prefix, with or without separators, and an exact match ranks first.
        The result is not paged: narrow the query instead. A `q` that is empty after trimming,
        longer than 120 characters or holding control characters answers `400`.
      operationId: searchCatalog
      parameters:
        - name: q
          in: query
          required: true
          schema: { type: string, minLength: 1, maxLength: 120 }
      responses:
        '200': { $ref: '#/components/responses/SearchResults' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
  /v1/releases:
    get:
      summary: List releases
      operationId: listReleases
      parameters:
        [{ $ref: '#/components/parameters/limit' }, { $ref: '#/components/parameters/after' }]
      responses:
        '200': { $ref: '#/components/responses/ReleasePage' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
    post:
      summary: Create a release
      operationId: createRelease
      description: Requires catalog:write; audited as the key agent. No update or delete operation.
      parameters:
        - $ref: '#/components/parameters/idempotency'
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/CreateRelease' }
      responses:
        '201':
          description: Created, or the original successful idempotent response.
          content:
            application/json:
              schema:
                type: object
                required: [release]
                properties:
                  release: { $ref: '#/components/schemas/Release' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '409': { $ref: '#/components/responses/Error' }
  /v1/releases/{id}:
    get:
      summary: Get a release with its tracks, credits and artists
      operationId: getRelease
      parameters: [{ $ref: '#/components/parameters/id' }]
      responses:
        '200': { $ref: '#/components/responses/ReleaseDetail' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '404': { $ref: '#/components/responses/Error' }
  /v1/recordings:
    get:
      summary: List recordings
      operationId: listRecordings
      parameters:
        [{ $ref: '#/components/parameters/limit' }, { $ref: '#/components/parameters/after' }]
      responses:
        '200': { $ref: '#/components/responses/RecordingPage' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
    post:
      summary: Create a recording
      operationId: createRecording
      description: Requires catalog:write; audited as the key agent. No update or delete operation.
      parameters:
        - $ref: '#/components/parameters/idempotency'
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/CreateRecording' }
      responses:
        '201':
          description: Created, or the original successful idempotent response.
          content:
            application/json:
              schema:
                type: object
                required: [recording]
                properties:
                  recording: { $ref: '#/components/schemas/Recording' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '409': { $ref: '#/components/responses/Error' }
  /v1/recordings/{id}:
    get:
      summary: Get a recording with its releases and credits
      operationId: getRecording
      parameters: [{ $ref: '#/components/parameters/id' }]
      responses:
        '200': { $ref: '#/components/responses/RecordingDetail' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '404': { $ref: '#/components/responses/Error' }
  /v1/recordings/{id}/analysis:
    get:
      summary: Get the analysis stored for a recording
      description: |
        The latest AudioKit results stored for the recording, one card each for loudness, format
        (`probe`), waveform, preview, tempo, key and tags. A card is `pending` while a job is
        queued or running, or while none has run, `failed` with a `reason`, or `done` with a
        `result`. The last good `result` stays visible while a newer run is pending or failed.
        This reads what is stored and runs nothing.
      operationId: getRecordingAnalysis
      parameters: [{ $ref: '#/components/parameters/id' }]
      responses:
        '200': { $ref: '#/components/responses/RecordingAnalysis' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '404': { $ref: '#/components/responses/Error' }
  /v1/artists:
    get:
      summary: List artists
      operationId: listArtists
      parameters:
        [{ $ref: '#/components/parameters/limit' }, { $ref: '#/components/parameters/after' }]
      responses:
        '200': { $ref: '#/components/responses/ArtistPage' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
    post:
      summary: Create an artist
      operationId: createArtist
      description: Requires catalog:write; audited as the key agent. No update or delete operation.
      parameters:
        - $ref: '#/components/parameters/idempotency'
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/CreateArtist' }
      responses:
        '201':
          description: Created, or the original successful idempotent response.
          content:
            application/json:
              schema:
                type: object
                required: [artist]
                properties:
                  artist: { $ref: '#/components/schemas/Artist' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '409': { $ref: '#/components/responses/Error' }
  /v1/releases/{id}/tracks:
    post:
      summary: Add a track to a release
      operationId: addTrack
      description: |
        Requires catalog:write; audited as the key agent. No update or delete operation.
        An `id` that is not a UUID answers `404`. A well-formed `id` that matches no release
        answers `400`.
      parameters:
        - $ref: '#/components/parameters/id'
        - $ref: '#/components/parameters/idempotency'
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/AddTrack' }
      responses:
        '201':
          description: Created, or the original successful idempotent response.
          content:
            application/json:
              schema:
                type: object
                required: [recording]
                properties:
                  recording: { $ref: '#/components/schemas/Recording' }
        '400': { $ref: '#/components/responses/Error' }
        '401': { $ref: '#/components/responses/Error' }
        '403': { $ref: '#/components/responses/Error' }
        '404': { $ref: '#/components/responses/Error' }
        '409': { $ref: '#/components/responses/Error' }
components:
  securitySchemes:
    apiKey: { type: http, scheme: bearer, description: 'lk_<prefix>_<secret>' }
  parameters:
    id: { name: id, in: path, required: true, schema: { type: string, format: uuid } }
    limit:
      { name: limit, in: query, schema: { type: integer, minimum: 1, maximum: 200, default: 50 } }
    after: { name: after, in: query, schema: { type: string, format: uuid } }
    idempotency:
      name: Idempotency-Key
      in: header
      required: false
      description: >-
        1–200 printable non-space ASCII characters. Retained with the response; scoped to this key
        actor and route.
      schema: { type: string, minLength: 1, maxLength: 200, pattern: '^[\x21-\x7e]+$' }
  responses:
    ReleasePage:
      description: A page of releases, oldest first
      content:
        application/json:
          schema: { $ref: '#/components/schemas/ReleasePage' }
    RecordingPage:
      description: A page of recordings, oldest first
      content:
        application/json:
          schema: { $ref: '#/components/schemas/RecordingPage' }
    ArtistPage:
      description: A page of artists, oldest first
      content:
        application/json:
          schema: { $ref: '#/components/schemas/ArtistPage' }
    ReleaseDetail:
      description: One release
      content:
        application/json:
          schema:
            type: object
            required: [release]
            properties:
              release: { $ref: '#/components/schemas/ReleaseDetail' }
    RecordingDetail:
      description: One recording
      content:
        application/json:
          schema:
            type: object
            required: [recording]
            properties:
              recording: { $ref: '#/components/schemas/RecordingDetail' }
    SearchResults:
      description: Matching releases, recordings and artists
      content:
        application/json:
          schema: { $ref: '#/components/schemas/SearchResults' }
    RecordingAnalysis:
      description: The analysis stored for a recording
      content:
        application/json:
          schema:
            type: object
            required: [analysis]
            properties:
              analysis: { $ref: '#/components/schemas/Analysis' }
    Error:
      description: An error
      content:
        application/json:
          schema: { $ref: '#/components/schemas/Error' }
  schemas:
    Error:
      type: object
      required: [error]
      properties:
        error:
          type: object
          required: [code, message]
          properties: { code: { type: string }, message: { type: string } }
    Id: { type: string, format: uuid }
    Timestamp: { type: string, format: date-time }
    ReleaseType: { type: string, enum: [single, ep, album, compilation] }
    CreditRole:
      type: string
      enum: [main, featured, remixer, producer, writer, composer, mixer, mastering]
    ReleasePage:
      type: object
      required: [data, next_cursor]
      properties:
        data: { type: array, items: { $ref: '#/components/schemas/ReleaseSummary' } }
        next_cursor: { type: [string, 'null'], format: uuid }
    RecordingPage:
      type: object
      required: [data, next_cursor]
      properties:
        data: { type: array, items: { $ref: '#/components/schemas/RecordingSummary' } }
        next_cursor: { type: [string, 'null'], format: uuid }
    ArtistPage:
      type: object
      required: [data, next_cursor]
      properties:
        data: { type: array, items: { $ref: '#/components/schemas/Artist' } }
        next_cursor: { type: [string, 'null'], format: uuid }
    Artist:
      type: object
      additionalProperties: false
      required: [id, display_name, kind, created_at]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        display_name: { type: string, minLength: 1 }
        kind: { type: string, enum: [person, group, unknown] }
        created_at: { $ref: '#/components/schemas/Timestamp' }
    Release:
      type: object
      required: [id]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        title: { type: string, minLength: 1 }
        version_title: { type: [string, 'null'] }
        release_date: { type: [string, 'null'], description: YYYY-MM-DD or blank. }
        catalog_number: { type: [string, 'null'] }
        upc: { type: string, description: 12 or 13 digits with valid check digit. }
        label_id: { $ref: '#/components/schemas/Id' }
        genre: { type: [string, 'null'] }
        subgenre: { type: [string, 'null'] }
        type: { $ref: '#/components/schemas/ReleaseType' }
        created_at: { $ref: '#/components/schemas/Timestamp' }
        updated_at: { $ref: '#/components/schemas/Timestamp' }
    CreateRelease:
      type: object
      additionalProperties: false
      required: [title, upc, label_id]
      properties:
        title: { type: string, minLength: 1 }
        version_title: { type: string }
        release_date: { type: string, description: YYYY-MM-DD or blank. }
        catalog_number: { type: string }
        upc: { type: string, description: 12 or 13 digits with valid check digit. }
        label_id: { $ref: '#/components/schemas/Id' }
        genre: { type: string }
        subgenre: { type: string }
    CreateRecording:
      type: object
      additionalProperties: false
      required: [title, isrc]
      properties:
        title: { type: string, minLength: 1 }
        version_title: { type: string }
        isrc: { type: string, description: 'ISRC, normalized to 12 uppercase letters and digits.' }
        duration: { type: string, description: 'Optional mm:ss length; blank means unknown.' }
        genre: { type: string }
        subgenre: { type: string }
        ai_use:
          type: [string, 'null']
          enum: [none, partly, all, null]
          description: >-
            Declare generative-AI use: `none`, `partly` or `all`. Leave it out or send `null`
            for not declared.
        ai_use_parts:
          type: array
          items: { $ref: '#/components/schemas/AiUsePart' }
          description: Only with `partly` or `all`.
    AiUsePart:
      type: string
      enum: [vocals, instruments, post_production]
    CreateArtist:
      type: object
      additionalProperties: false
      required: [display_name]
      properties:
        display_name: { type: string, minLength: 1 }
    AddTrack:
      oneOf:
        - type: object
          additionalProperties: false
          required: [mode, recording_id, disc, position]
          properties:
            mode: { const: existing }
            recording_id: { $ref: '#/components/schemas/Id' }
            disc: { type: integer, minimum: 1, maximum: 2147483647 }
            position: { type: integer, minimum: 1, maximum: 2147483647 }
        - type: object
          additionalProperties: false
          required: [mode, title, isrc, disc, position]
          properties:
            mode: { const: new }
            title: { type: string, minLength: 1 }
            version_title: { type: string }
            isrc:
              { type: string, description: 'ISRC, normalized to 12 uppercase letters and digits.' }
            duration: { type: string, description: 'Optional mm:ss length; blank means unknown.' }
            genre: { type: string }
            subgenre: { type: string }
            ai_use:
              type: [string, 'null']
              enum: [none, partly, all, null]
              description: >-
                Declare generative-AI use: `none`, `partly` or `all`. Leave it out or send `null`
                for not declared.
            ai_use_parts:
              type: array
              items: { $ref: '#/components/schemas/AiUsePart' }
              description: Only with `partly` or `all`.
            disc: { type: integer, minimum: 1, maximum: 2147483647 }
            position: { type: integer, minimum: 1, maximum: 2147483647 }
    ReleaseSummary:
      type: object
      required:
        [id, title, version_title, type, release_date, upc, catalog_number, label, updated_at]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        title: { type: string }
        version_title: { type: [string, 'null'] }
        type: { $ref: '#/components/schemas/ReleaseType' }
        release_date: { type: [string, 'null'], format: date }
        upc: { type: string }
        catalog_number: { type: [string, 'null'] }
        label: { type: string, description: "The imprint's name." }
        updated_at: { $ref: '#/components/schemas/Timestamp' }
    RecordingSummary:
      type: object
      required:
        [id, isrc, title, version_title, duration_ms, genre, ai_use, ai_use_parts, updated_at]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        isrc: { type: string }
        title: { type: string }
        version_title: { type: [string, 'null'] }
        duration_ms: { type: [integer, 'null'] }
        genre: { type: [string, 'null'] }
        ai_use:
          type: [string, 'null']
          enum: [none, partly, all, null]
          description: >-
            The label's own declaration of generative-AI use. `none` is made without,
            `partly` and `all` are made partly or entirely with. `null` means not declared,
            which is not the same as `none`.
        ai_use_parts:
          type: array
          items: { $ref: '#/components/schemas/AiUsePart' }
          description: Which parts used generative AI. Empty unless `ai_use` is `partly` or `all`.
        updated_at: { $ref: '#/components/schemas/Timestamp' }
    Recording:
      type: object
      required:
        [
          id,
          isrc,
          title,
          version_title,
          duration_ms,
          genre,
          subgenre,
          ai_use,
          ai_use_parts,
          created_at,
          updated_at
        ]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        isrc: { type: string }
        title: { type: string }
        version_title: { type: [string, 'null'] }
        duration_ms: { type: [integer, 'null'] }
        genre: { type: [string, 'null'] }
        subgenre: { type: [string, 'null'] }
        ai_use:
          type: [string, 'null']
          enum: [none, partly, all, null]
          description: >-
            The label's own declaration of generative-AI use. `none` is made without,
            `partly` and `all` are made partly or entirely with. `null` means not declared,
            which is not the same as `none`.
        ai_use_parts:
          type: array
          items: { $ref: '#/components/schemas/AiUsePart' }
          description: Which parts used generative AI. Empty unless `ai_use` is `partly` or `all`.
        created_at: { $ref: '#/components/schemas/Timestamp' }
        updated_at: { $ref: '#/components/schemas/Timestamp' }
    ReleaseDetail:
      type: object
      required:
        [
          id,
          label_id,
          label,
          upc,
          catalog_number,
          title,
          version_title,
          type,
          release_date,
          genre,
          subgenre,
          created_at,
          updated_at,
          artists,
          tracks
        ]
      properties:
        id: { $ref: '#/components/schemas/Id' }
        label_id: { $ref: '#/components/schemas/Id' }
        label: { type: string, description: "The imprint's name." }
        upc: { type: string }
        catalog_number: { type: [string, 'null'] }
        title: { type: string }
        version_title: { type: [string, 'null'] }
        type: { $ref: '#/components/schemas/ReleaseType' }
        release_date: { type: [string, 'null'], format: date }
        genre: { type: [string, 'null'] }
        subgenre: { type: [string, 'null'] }
        created_at: { $ref: '#/components/schemas/Timestamp' }
        updated_at: { $ref: '#/components/schemas/Timestamp' }
        artists:
          type: array
          description: The release's main artists, in credit order.
          items:
            type: object
            required: [id, name, credit_id, approved_at]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              name: { type: string }
              credit_id: { $ref: '#/components/schemas/Id' }
              approved_at: { type: [string, 'null'], format: date-time }
        tracks:
          type: array
          items:
            type: object
            required: [position, disc, recording, credits]
            properties:
              position: { type: integer, minimum: 1 }
              disc: { type: integer, minimum: 1 }
              recording: { $ref: '#/components/schemas/Recording' }
              credits:
                type: array
                items:
                  type: object
                  required: [id, approved_at, recording_id, role, position, party_id, name]
                  properties:
                    id: { $ref: '#/components/schemas/Id' }
                    approved_at: { type: [string, 'null'], format: date-time }
                    recording_id: { $ref: '#/components/schemas/Id' }
                    role: { $ref: '#/components/schemas/CreditRole' }
                    position: { type: integer, minimum: 0 }
                    party_id: { $ref: '#/components/schemas/Id' }
                    name: { type: string }
    RecordingDetail:
      type: object
      required: [recording, releases, credits]
      properties:
        recording: { $ref: '#/components/schemas/Recording' }
        releases:
          type: array
          description: The releases the recording is on, newest first.
          items:
            type: object
            required: [id, title, release_date, catalog_number, position]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              title: { type: string }
              release_date: { type: [string, 'null'], format: date }
              catalog_number: { type: [string, 'null'] }
              position: { type: integer, minimum: 1 }
        credits:
          type: array
          items:
            type: object
            required: [id, role, position, source, approved_at, party_id, name]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              role: { $ref: '#/components/schemas/CreditRole' }
              position: { type: integer, minimum: 0 }
              source:
                { type: string, description: 'Where the credit came from, such as an import.' }
              approved_at: { type: [string, 'null'], format: date-time }
              party_id: { $ref: '#/components/schemas/Id' }
              name: { type: string }
    SearchResults:
      type: object
      required: [query, releases, recordings, artists]
      properties:
        query: { type: string, description: 'The query as searched, whitespace collapsed.' }
        releases:
          type: array
          maxItems: 25
          items:
            type: object
            required: [id, title, version_title, catalog_number, upc, release_date, label, artists]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              title: { type: string }
              version_title: { type: [string, 'null'] }
              catalog_number: { type: [string, 'null'] }
              upc: { type: string }
              release_date: { type: [string, 'null'], format: date }
              label: { type: string }
              artists: { type: array, items: { type: string } }
        recordings:
          type: array
          maxItems: 25
          items:
            type: object
            required: [id, title, version_title, isrc, artists]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              title: { type: string }
              version_title: { type: [string, 'null'] }
              isrc: { type: string }
              artists: { type: array, items: { type: string } }
        artists:
          type: array
          maxItems: 25
          items:
            type: object
            required: [id, name, credits]
            properties:
              id: { $ref: '#/components/schemas/Id' }
              name: { type: string }
              credits: { type: integer, minimum: 0, description: Credits the artist holds. }
    Analysis:
      type: object
      required: [loudness, probe, waveform, preview, tempo, key, tags]
      properties:
        loudness: { $ref: '#/components/schemas/AnalysisCard' }
        probe: { $ref: '#/components/schemas/AnalysisCard' }
        waveform: { $ref: '#/components/schemas/AnalysisCard' }
        preview: { $ref: '#/components/schemas/AnalysisCard' }
        tempo: { $ref: '#/components/schemas/AnalysisCard' }
        key: { $ref: '#/components/schemas/AnalysisCard' }
        tags: { $ref: '#/components/schemas/AnalysisCard' }
    AnalysisCard:
      type: object
      required:
        [key, label, status, reason, job_id, result_job_id, requested_at, finished_at, result]
      properties:
        key: { type: string, enum: [probe, loudness, waveform, preview, tempo, key, tags] }
        label: { type: string }
        status: { type: string, enum: [pending, failed, done] }
        reason: { type: [string, 'null'], description: Why the newest job failed. }
        job_id: { type: [string, 'null'], format: uuid, description: The newest job. }
        result_job_id:
          { type: [string, 'null'], format: uuid, description: 'The job `result` comes from.' }
        requested_at: { type: [string, 'null'], format: date-time }
        finished_at: { type: [string, 'null'], format: date-time }
        result:
          description: The stored AudioKit result, or null while none has succeeded. Its shape depends on the card.
```
