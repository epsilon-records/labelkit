# Agent access and artist consent

Implementation notes for EPSILON-512. These describe the existing controls and the remaining decision.

## Credentials and boundaries

- A signed-in person uses their label membership and role. Interactive scope checks reject agent memberships and API credentials. Owners and rights administrators manage consent. Owners and catalogue managers can review proposals and request processing.
- Each public API key has a distinct synthetic `agent` membership. Authentication requires the active key, its original label and agent membership, and an open label. The request hook pins every database transaction to that label using the RLS mechanism from [0051](https://github.com/epsilon-records/knowledge/blob/main/labelkit/decisions/0051-sessions-scoped-per-label-domain.md). The route also checks the key's scope.
- `catalog:read` includes existing recording analysis. The six [MCP tools](../packages/mcp/src/tools.ts) search, list or read. They use the configured API key. `processing:request` alone grants no read, approval or consent access. There is no public job submission or consent endpoint.
- [0043](https://github.com/epsilon-records/knowledge/blob/main/labelkit/decisions/0043-create-in-api-cli-mcp-and-ui.md) permits explicitly scoped API creates. The artist, release, recording and track helpers require a matching write key for agent actors. RLS checks active write authority. Adding a track can refresh the derived release type. Direct manual edits and approvals remain outside the key's authority.
- Agent suggestions stay pending for a human reviewer. The decision service rejects the agent author even after a role change. No API or MCP tool accepts a suggestion on a reviewer's behalf.

## AudioKit

[0102](https://github.com/epsilon-records/knowledge/blob/main/audiokit/decisions/0102-voice-tools-consent-and-who-may-run-them.md) requires linked signed agreements for voice and generation consent. Agents cannot create agreements, grant or withdraw consent, upload masters or enqueue jobs. A database authorization lookup can record an agent decision. A gated dispatch requires a matching user decision and rechecks authorization on retry. Neither a key scope nor a suggestion substitutes for that decision.

See [withdrawal handling](audiokit-withdrawal.md) for cancellation races and unresolved output provenance. These safeguards add no deletion path or provider operations.

## Decision still needed

Every integration key has the same agent role. A process using a copied write key can make the same creates as its authorised holder. A client name, user agent or MCP annotation cannot establish who controls a bearer token. Keep autonomous tools on read-only credentials.

[Draft #271](https://github.com/epsilon-records/labelkit/pull/271) proposes MCP creates through the existing API. Before allowing autonomous writes, the owner needs to reconcile 0043 with the proposal-only requirement and specify how the server should distinguish trusted integrations from autonomous callers. Record the credential boundary and any required human confirmation in knowledge. No separate credential class or confirmation policy is assumed here.
