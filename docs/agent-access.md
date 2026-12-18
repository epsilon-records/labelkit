# Agent access and artist consent

Implementation notes for EPSILON-512. These describe the owner decision and its rollout.

## Credentials and boundaries

- A signed-in person uses their label membership and role. Interactive scope checks reject agent memberships and API credentials. Owners and rights administrators manage consent. Owners and catalogue managers can review proposals and request processing.
- Each public API key has a distinct synthetic `agent` membership. Authentication requires the active key, its original label and agent membership, and an open label. The request hook pins every database transaction to that label using the RLS mechanism from [0051](https://github.com/epsilon-records/knowledge/blob/main/labelkit/decisions/0051-sessions-scoped-per-label-domain.md). The route also checks the key's scope.
- `catalog:read` includes existing recording analysis. The six [MCP tools](../packages/mcp/src/tools.ts) search, list or read. They use the configured API key. `processing:request` alone grants no read, approval or consent access. There is no public job submission or consent endpoint.
- [0043](https://github.com/epsilon-records/knowledge/blob/main/labelkit/decisions/0043-create-in-api-cli-mcp-and-ui.md) permits explicitly scoped API creates. [Owner decision 0073](https://github.com/epsilon-records/knowledge/blob/main/labelkit/decisions/0073-owner-grants-for-catalogue-integrations.md) narrows that permission. The artist, release, recording and track helpers require a matching write key for agent actors. RLS checks active write authority. Adding a track can refresh the derived release type. Direct manual edits and approvals remain outside the key's authority.
- Agent suggestions stay pending for a human reviewer. The decision service rejects the agent author even after a role change. No API or MCP tool accepts a suggestion on a reviewer's behalf.

## AudioKit

[0102](https://github.com/epsilon-records/knowledge/blob/main/audiokit/decisions/0102-voice-tools-consent-and-who-may-run-them.md) requires linked signed agreements for voice and generation consent. Agents cannot create agreements, grant or withdraw consent, upload masters or enqueue jobs. A database authorization lookup can record an agent decision. A gated dispatch requires a matching user decision and rechecks authorization on retry. Neither a key scope nor a suggestion substitutes for that decision.

See [withdrawal handling](audiokit-withdrawal.md) for cancellation races and unresolved output provenance. These safeguards add no deletion path or provider operations.

## Owner decision for EPSILON-512

AI tools may read with permission and propose changes. Only an independent human reviewer may approve a proposal. Give AI and MCP clients their own read credentials. [Draft #271](https://github.com/epsilon-records/labelkit/pull/271) stays separate.

Direct API and CLI creation requires a fresh credential for each trusted integration. A label owner must name the integration and explicitly authorise creation in **Organisation → API keys**. Each grant creates a new key and agent. The owner can revoke each key independently. The audit log records the owner, key ID, name, public prefix and granted scopes at issue, and the revoking owner and key ID at revocation. Catalogue writes identify the agent. A copied bearer conveys the same authority to any holder. Keep trusted credentials out of AI clients and revoke any exposed key.

## Migration and rotation

1. Pause automated creates and reconcile outstanding requests before rotation. Receipts belong to one actor and route. Retrying under a new key can create a duplicate.
2. Apply 0057 after 0056 from #392 through the automatic migration workflow. No keys, memberships or receipts are deleted or promoted. All existing write permissions immediately become ineffective, including write-only credentials. Authorised reads continue. Human forms and review are unchanged.
3. Issue a new key per integration at `/org/api-keys`. Select read only if needed. Processing uses a separate key. Copy the new secret once into the trusted integration. Verify access, resume creates, and revoke unused keys. The ten-key limit still applies. At capacity, retire an unused key first.
4. To withdraw a grant, revoke that key. To rotate, repeat the process with a new credential. Revocation waits for an authorised in-flight transaction. Later attempts cannot fetch even a successful receipt.

The stored `integration:create` permission maps to the existing public `catalog:write` scope. The previous application ignores the new marker. Its old write keys fail database policies for both writes and receipt reads, and its six-argument issuance function refuses write grants. The new application ignores historical write strings even before migration and cannot issue a grant until 0057 is installed. During a mixed rollout, wait for both versions to be current before resuming automation. Roll back application code only, keeping 0057 in place. Restoring the old database policies would restore shared-key writes.

### Cutover and retries

The database change is the enforcement boundary for the previous application. Migration 0057 takes exclusive locks on receipt and catalogue tables before changing key permissions. This lets statements using the previous policy finish first. A previously authorised transaction may commit during that drain. A statement queued behind the migration must pass the new policy. Reads and manual writes may wait briefly. The five-second lock timeout applies per lock. If acquisition fails, the migration transaction rolls back. Check the automatic migration result and ledger before relying on enforcement across older instances.

An older app may still display the historical write scope. It cannot retrieve a prior receipt after cutover and may report a duplicate conflict when retrying a create that already committed. A denied retry or a lost response does not establish that the original request failed. Check the catalogue and audit log before issuing any new request. The same idempotency key under a replacement credential starts a **different** request.

The owner sees the secret in the successful creation response only, marked private and non-cacheable. Lists and audit events omit both the secret and its hash. Never paste the response, an authorisation header or a credential into logs or support requests.
