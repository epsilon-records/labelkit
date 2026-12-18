/**
 * Row-level-security behaviour, as data.
 *
 * Why this exists: RLS was the one security-relevant layer in ERMS with no behavioural test
 * anywhere. The suite ran migrations on PostgreSQL 17 in CI and asserted role/policy *counts*,
 * which proves the DDL executed — not that a cross-org read is denied, that a session-less request
 * fails closed, or that a request shaped like Supabase's own API (a role that holds SELECT on the
 * tables but matches no policy) sees nothing.
 *
 * Each case opens a transaction, assumes a role, sets the claim the app sets, runs one probe, and
 * rolls back. The assumption mechanism is deliberately the app's own — `set_config('role', …)` plus
 * `set_config('request.jwt.claim.sub', …)` from `src/lib/server/db/scoped.ts` — so a change to how
 * the app scopes a request moves these results or breaks them.
 *
 * A case may also carry `pin` (the value of app.pinned_org for the transaction; undefined leaves it
 * unset), `setup` (statements run as the case's role before the probe) and `probeAsOwner` (switch to
 * the owner connection's role after `setup`, to read what the role itself cannot see).
 *
 * Cases are flagged with what the engine must provide, and hosts skip what they cannot honour:
 *  - `requiresSupabaseRoles` — needs Supabase's own `anon`/`authenticated`/`service_role`. These
 *    are NOT created here on purpose: an earlier revision of this file fabricated them and granted
 *    `SELECT` only, while a real Supabase grants `anon`/`authenticated` INSERT, UPDATE, DELETE,
 *    REFERENCES, TRIGGER and TRUNCATE on every migrated table. A simulation that hands out fewer
 *    privileges than production can pass a test production would fail, which is the opposite of
 *    what a security fixture is for. Both hosts run on the Supabase stack, which has the real roles
 *    and real grants; scripts/rls-behavior.mjs pointed at plain Postgres skips these cases rather
 *    than imitating them.
 *  - `requiresBypassRls` — needs an engine that honours BYPASSRLS (in-process engines do not).
 *
 * Consumed twice, both on the local Supabase stack:
 *  - src/lib/server/rls-behavior.test.ts  (vitest, `pnpm test`, in a fresh copy of the migrated template)
 *  - scripts/rls-behavior.mjs             (the stack's own database, the one PostgREST serves)
 */

export const IDS = {
	orgA: 'a0000000-0000-4000-8000-00000000000a',
	orgB: 'b0000000-0000-4000-8000-00000000000b',
	labelA: 'c0000000-0000-4000-8000-00000000000c',
	labelB: 'd0000000-0000-4000-8000-00000000000d',
	// Written by probes that must clean up after themselves (each case rolls back anyway).
	sneakLabel: 'e0000000-0000-4000-8000-00000000000e',
	freshLabel: 'f0000000-0000-4000-8000-00000000000f',
	// u1 owns org A only. u2 owns org B. u3 has no membership anywhere.
	u1: '11111111-1111-4111-8111-111111111111',
	u2: '22222222-2222-4222-8222-222222222222',
	u3: '33333333-3333-4333-8333-333333333333',
	// Member management (EPSILON-87): u4 is a viewer in A, u5 is invited by the probes, and u6 is
	// B's second owner — so B has two owners while A's only owner is u1.
	u4: '44444444-4444-4444-8444-444444444444',
	u5: '55555555-5555-4555-8555-555555555555',
	u6: '66666666-6666-4666-8666-666666666666',
	// Label sessions (knowledge labelkit 0051): u7 is a catalog manager in BOTH orgs, so a pin to one
	// label has something real to hide. pinOther is an org id nobody belongs to.
	u7: '77777777-7777-4777-8777-777777777777',
	pinOther: '99999999-0000-4000-8000-000000000099'
};

export const SEED_SQL = [
	`INSERT INTO orgs (id, name, slug) VALUES
		('${IDS.orgA}', 'Alpha Records', 'alpha'),
		('${IDS.orgB}', 'Beta Records', 'beta')`,
	`INSERT INTO memberships (org_id, user_id, role) VALUES
		('${IDS.orgA}', '${IDS.u1}', 'owner'),
		('${IDS.orgA}', '${IDS.u4}', 'viewer'),
		('${IDS.orgB}', '${IDS.u2}', 'owner'),
		('${IDS.orgB}', '${IDS.u6}', 'owner'),
		('${IDS.orgA}', '${IDS.u7}', 'catalog_manager'),
		('${IDS.orgB}', '${IDS.u7}', 'catalog_manager')`,
	`INSERT INTO labels (id, org_id, name) VALUES
		('${IDS.labelA}', '${IDS.orgA}', 'Alpha Sound'),
		('${IDS.labelB}', '${IDS.orgB}', 'Beta Sound')`
];

export const TEARDOWN_SQL = [
	`DELETE FROM labels WHERE id IN ('${IDS.labelA}', '${IDS.labelB}', '${IDS.sneakLabel}', '${IDS.freshLabel}')`,
	// Deleting the orgs cascades to their memberships. Deleting a sole owner's membership on its own
	// is refused by the last-owner rule (0017_members_manage.sql), so the orgs go first.
	`DELETE FROM orgs WHERE id IN ('${IDS.orgA}', '${IDS.orgB}')`,
	`DELETE FROM memberships WHERE user_id IN ('${IDS.u1}', '${IDS.u2}', '${IDS.u3}', '${IDS.u4}', '${IDS.u5}', '${IDS.u6}', '${IDS.u7}')`
];

/**
 * `role` + `claim: null` means no session at all. `expect` is a scalar, or `'error'` for a probe
 * that must be refused (`errorCode` is the SQLSTATE Postgres has to raise, so a policy that
 * silently filters is not confused with one that blocks a write). `errorMatch`, when set, is a
 * pattern the refusal's message must match as well, for cases where a refusal for another reason
 * (say, row-level security instead of the last-owner rule) would be a false pass.
 */
/**
 * @type {{
 *   name: string; role: string; claim: string | null; probe: string; expect: string;
 *   errorCode?: string; errorMatch?: string; requiresSupabaseRoles?: boolean;
 *   requiresBypassRls?: boolean; pin?: string; setup?: string[]; probeAsOwner?: boolean;
 * }[]}
 */
export const RLS_CASES = [
	{
		name: 'a member reads their own org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `SELECT count(*) FROM labels WHERE org_id = '${IDS.orgA}'`,
		expect: '1'
	},
	{
		name: 'a member cannot read another org, even by explicit id',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `SELECT count(*) FROM labels WHERE org_id = '${IDS.orgB}'`,
		expect: '0'
	},
	{
		name: 'an unfiltered read returns only the caller org across all labels',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: 'SELECT count(*) FROM labels',
		expect: '1'
	},
	{
		name: 'the orgs table is member-scoped too',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: 'SELECT count(*) FROM orgs',
		expect: '1'
	},
	{
		name: 'UPDATE across orgs affects no rows',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH upd AS (
			UPDATE labels SET name = 'hijacked' WHERE org_id = '${IDS.orgB}' RETURNING 1
		) SELECT count(*) FROM upd`,
		expect: '0'
	},
	{
		name: 'DELETE across orgs affects no rows',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH del AS (
			DELETE FROM labels WHERE org_id = '${IDS.orgB}' RETURNING 1
		) SELECT count(*) FROM del`,
		expect: '0'
	},
	{
		name: 'INSERT into another org is refused, not filtered',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `INSERT INTO labels (id, org_id, name)
			VALUES ('${IDS.sneakLabel}', '${IDS.orgB}', 'sneaked in')`,
		expect: 'error',
		errorCode: '42501' // new row violates row-level security policy
	},
	{
		name: 'INSERT into the caller own org is allowed for an owner',
		role: 'labelkit_app',
		claim: IDS.u1,
		// The id is supplied because labels.id is generated by the app (uuidv7), not by the
		// database — a probe that omitted it would fail on the constraint, not on the policy.
		probe: `WITH ins AS (
			INSERT INTO labels (id, org_id, name)
			VALUES ('${IDS.freshLabel}', '${IDS.orgA}', 'Fresh Alpha') RETURNING 1
		) SELECT count(*) FROM ins`,
		expect: '1'
	},
	{
		name: 'no session claim means no rows at all (fail closed)',
		role: 'labelkit_app',
		claim: null,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		name: 'a user with no membership reads nothing',
		role: 'labelkit_app',
		claim: IDS.u3,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		name: 'the claim is not the org: a member of A cannot pass B id as sub',
		role: 'labelkit_app',
		claim: IDS.u2,
		probe: `SELECT count(*) FROM labels WHERE id = '${IDS.labelA}'`,
		expect: '0'
	},
	// Member management (EPSILON-87, decision 0020). Invites are INSERTs into memberships, role
	// changes UPDATE its role column, removals DELETE. Only an org's owners may do any of it, only
	// in that org, and the org always keeps an owner.
	{
		name: 'members: an owner invites into their own org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH ins AS (
			INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgA}', '${IDS.u5}', 'catalog_manager') RETURNING 1
		) SELECT count(*) FROM ins`,
		expect: '1'
	},
	{
		name: 'members: a cross-org invite is refused, not filtered',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgB}', '${IDS.u5}', 'viewer')`,
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'members: an owner cannot place themselves in another org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgB}', '${IDS.u1}', 'owner')`,
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'members: a non-owner cannot invite, even into their own org',
		role: 'labelkit_app',
		claim: IDS.u4,
		probe: `INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgA}', '${IDS.u5}', 'viewer')`,
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'members: the agent role cannot be handed to a person',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgA}', '${IDS.u5}', 'agent')`,
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'members: an owner changes a role in their own org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH upd AS (
			UPDATE memberships SET role = 'rights_admin'
			WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u4}' RETURNING 1
		) SELECT count(*) FROM upd`,
		expect: '1'
	},
	{
		name: 'members: an owner cannot change a role in another org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH upd AS (
			UPDATE memberships SET role = 'viewer'
			WHERE org_id = '${IDS.orgB}' AND user_id = '${IDS.u6}' RETURNING 1
		) SELECT count(*) FROM upd`,
		expect: '0'
	},
	{
		name: 'members: a viewer cannot promote themselves',
		role: 'labelkit_app',
		claim: IDS.u4,
		probe: `WITH upd AS (
			UPDATE memberships SET role = 'owner'
			WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u4}' RETURNING 1
		) SELECT count(*) FROM upd`,
		expect: '0'
	},
	{
		name: 'members: a membership cannot be moved to another org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `UPDATE memberships SET org_id = '${IDS.orgB}'
			WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u4}'`,
		expect: 'error',
		errorCode: '42501', // permission denied: labelkit_app may update the role column only
		errorMatch: 'permission denied'
	},
	{
		name: 'members: an owner removes a member of their own org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH del AS (
			DELETE FROM memberships
			WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u4}' RETURNING 1
		) SELECT count(*) FROM del`,
		expect: '1'
	},
	{
		name: 'members: an owner cannot remove a member of another org',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `WITH del AS (
			DELETE FROM memberships WHERE org_id = '${IDS.orgB}' RETURNING 1
		) SELECT count(*) FROM del`,
		expect: '0'
	},
	{
		name: 'members: the last owner cannot step down (owners elsewhere do not count)',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `UPDATE memberships SET role = 'viewer'
			WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u1}'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'members: the last owner cannot be removed',
		role: 'labelkit_app',
		claim: IDS.u1,
		probe: `DELETE FROM memberships WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u1}'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'members: with a second owner in the org, an owner may step down',
		role: 'labelkit_app',
		claim: IDS.u2,
		probe: `WITH upd AS (
			UPDATE memberships SET role = 'viewer'
			WHERE org_id = '${IDS.orgB}' AND user_id = '${IDS.u2}' RETURNING 1
		) SELECT count(*) FROM upd`,
		expect: '1'
	},
	{
		name: 'members: removing every owner in one statement is refused',
		role: 'labelkit_app',
		claim: IDS.u2,
		probe: `DELETE FROM memberships WHERE org_id = '${IDS.orgB}' AND role = 'owner'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'members: bulk owner demotion is refused on the owner connection',
		role: 'postgres',
		claim: null,
		probe: `UPDATE memberships SET role = 'viewer' WHERE org_id = '${IDS.orgB}' AND role = 'owner'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'members: bulk owner demotion is refused under RLS',
		role: 'labelkit_app',
		claim: IDS.u2,
		probe: `UPDATE memberships SET role = 'viewer' WHERE org_id = '${IDS.orgB}' AND role = 'owner'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'members: the owner connection cannot move a sole owner to another org',
		role: 'postgres',
		claim: null,
		// Both orgs exist, and u1 has no destination membership: no FK or key collision.
		probe: `UPDATE memberships SET org_id = '${IDS.orgB}' WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u1}'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'membership identity is immutable'
	},
	{
		name: 'members: the owner connection cannot change membership user identity',
		role: 'postgres',
		claim: null,
		probe: `UPDATE memberships SET user_id = '${IDS.u5}' WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u4}'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'membership identity is immutable'
	},

	{
		name: 'members: the last-owner rule holds for the owner connection too',
		role: 'postgres',
		claim: null,
		probe: `DELETE FROM memberships WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u1}'`,
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		requiresSupabaseRoles: true,
		name: 'members: authenticated cannot write memberships (no PostgREST invite path)',
		role: 'authenticated',
		claim: IDS.u1,
		probe: `INSERT INTO memberships (org_id, user_id, role)
			VALUES ('${IDS.orgA}', '${IDS.u5}', 'viewer')`,
		expect: 'error',
		errorCode: '42501'
	},
	// The PostgREST-shaped surface (Supabase's own API, reached with the publishable key plus a
	// user JWT). The member-read policies carry no TO clause, so they apply to PUBLIC — which
	// means this path reads *within* the caller org, by design. What must not happen is a
	// cross-org read, or any write: every catalog write policy is addressed TO labelkit_app.
	{
		requiresSupabaseRoles: true,
		name: 'authenticated reads its own org through the public read policies',
		role: 'authenticated',
		claim: IDS.u1,
		probe: `SELECT count(*) FROM labels WHERE org_id = '${IDS.orgA}'`,
		expect: '1'
	},
	{
		requiresSupabaseRoles: true,
		name: 'authenticated cannot read another org',
		role: 'authenticated',
		claim: IDS.u1,
		probe: `SELECT count(*) FROM labels WHERE org_id = '${IDS.orgB}'`,
		expect: '0'
	},
	{
		requiresSupabaseRoles: true,
		name: 'authenticated with no claim reads nothing',
		role: 'authenticated',
		claim: null,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		requiresSupabaseRoles: true,
		name: 'authenticated cannot write: catalog writes are addressed to labelkit_app only',
		role: 'authenticated',
		claim: IDS.u1,
		probe: `INSERT INTO labels (id, org_id, name)
			VALUES ('${IDS.sneakLabel}', '${IDS.orgA}', 'via postgrest')`,
		expect: 'error',
		// Either refusal is correct here: no INSERT policy (42501 row security) or no
		// privilege at all (also 42501, permission denied). Both mean the write cannot happen.
		errorCode: '42501'
	},
	{
		requiresSupabaseRoles: true,
		name: 'anon has the same public read policies but no identity, so it reads nothing',
		role: 'anon',
		claim: null,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		requiresSupabaseRoles: true,
		name: 'anon cannot write either',
		role: 'anon',
		claim: null,
		probe: `INSERT INTO labels (id, org_id, name)
			VALUES ('${IDS.sneakLabel}', '${IDS.orgA}', 'via anon')`,
		expect: 'error',
		errorCode: '42501'
	},
	// Documented trust boundary, not an accident: service_role is the one role that bypasses RLS,
	// so it must have no login and never appear in a browser or a request path.
	{
		// Checked on the real server only: PGlite (any 0.5.x build) does not honour BYPASSRLS the
		// way Postgres on disk does, so this probe returns the RLS-filtered count there. Testing it
		// against CI's PostgreSQL 17 is the authoritative run; the vitest host skips it explicitly
		// rather than asserting a value that would encode an in-process quirk as the spec.
		requiresBypassRls: true,
		name: 'service_role is the sole BYPASSRLS role and sees both orgs',
		role: 'service_role',
		claim: null,
		probe: 'SELECT count(*) FROM labels',
		expect: '2'
	}
];

/**
 * The statement the app uses to assume a role and scope a request — the same two `set_config`
 * calls as `src/lib/server/db/scoped.ts`, transaction-local so nothing leaks to the next case.
 *
 * @param {string} role
 * @param {string | null} claim the subject the app would put in request.jwt.claim.sub, or null
 *   for a request with no session at all.
 * @param {string} [pin] the value of app.pinned_org, or undefined to leave it unset.
 */
export function assumeSql(role, claim, pin) {
	const sets = [`set_config('role', '${role}', true)`];
	// A label session pins the transaction to one org (scoped.ts `pinOrgId`). `undefined` sets
	// nothing at all, which is the setting never having existed; '' is the setting set and empty.
	if (pin !== undefined) sets.push(`set_config('app.pinned_org', '${pin}', true)`);
	if (claim === null) {
		sets.push(`set_config('request.jwt.claim.sub', '', true)`);
	} else {
		sets.push(`set_config('request.jwt.claim.sub', '${claim}', true)`);
	}
	return `SELECT ${sets.join(', ')}`;
}

// Anonymous metrics is a distinct execute-only role, never labelkit_app or a pretend user.
for (const role of [
	'anon',
	'authenticated',
	'labelkit_app',
	'labelkit_metrics_ingest',
	'labelkit_metrics_prune'
]) {
	for (const claim of [IDS.u1, IDS.u2]) {
		for (const probe of [
			'SELECT * FROM app_metrics.app_performance_daily',
			'INSERT INTO app_metrics.app_performance_daily VALUES (current_date,1,1,1,1)'
		])
			RLS_CASES.push({
				name: `${role}/${claim === IDS.u1 ? 'owner A' : 'owner B'} cannot access metrics table: ${probe.split(' ')[0]}`,
				role,
				claim,
				probe,
				expect: 'error',
				errorCode: '42501'
			});
		if (!role.startsWith('labelkit_metrics_'))
			RLS_CASES.push({
				name: `${role} cannot execute metrics as tenant owner`,
				role,
				claim,
				probe: 'SELECT app_metrics.record(1::smallint,1::smallint,1::smallint)',
				expect: 'error',
				errorCode: '42501'
			});
	}
}
for (const role of ['labelkit_metrics_ingest', 'labelkit_metrics_prune']) {
	RLS_CASES.push({
		requiresSupabaseRoles: true,
		name: `${role} has no catalogue rights`,
		role,
		claim: null,
		probe: 'SELECT * FROM public.labels',
		expect: 'error',
		errorCode: '42501'
	});
	RLS_CASES.push({
		requiresSupabaseRoles: true,
		name: `${role} cannot execute the other machine capability`,
		role,
		claim: null,
		probe:
			role === 'labelkit_metrics_ingest'
				? 'SELECT app_metrics.prune()'
				: 'SELECT app_metrics.record(1::smallint,1::smallint,1::smallint)',
		expect: 'error',
		errorCode: '42501'
	});
}

// The Send Email hook's lookup (migration 0025, EPSILON-147): only labelkit_auth_email may call it, and
// that role can read nothing else. A signed-in user must not learn another account's labels.
for (const role of ['anon', 'authenticated', 'labelkit_app']) {
	RLS_CASES.push({
		requiresSupabaseRoles: role !== 'labelkit_app',
		name: `${role} cannot call the auth email org lookup`,
		role,
		claim: role === 'anon' ? null : IDS.u1,
		probe: `SELECT app_auth_email.member_org_ids('${IDS.u2}')`,
		expect: 'error',
		errorCode: '42501'
	});
}
RLS_CASES.push({
	requiresSupabaseRoles: false,
	name: 'labelkit_auth_email reads one account’s org ids through the lookup',
	role: 'labelkit_auth_email',
	claim: null,
	probe: `SELECT array_to_string(app_auth_email.member_org_ids('${IDS.u1}'), ',')`,
	expect: IDS.orgA
});
for (const probe of [
	'SELECT count(*) FROM public.memberships',
	'SELECT count(*) FROM public.labels'
]) {
	RLS_CASES.push({
		requiresSupabaseRoles: false,
		name: `labelkit_auth_email has no table rights: ${probe}`,
		role: 'labelkit_auth_email',
		claim: null,
		probe,
		expect: 'error',
		errorCode: '42501'
	});
}

// webhook_events is written only by the AudioKit webhook route on the owner connection. It once
// shipped without RLS while anon and authenticated held every privilege on it. RLS does not
// govern TRUNCATE, so the migration revokes the grants too; these cases pin both.
const WEBHOOK_EVENT_ID = '99999999-9999-4999-8999-999999999999';
for (const role of ['anon', 'authenticated']) {
	const claim = role === 'anon' ? null : IDS.u1;
	for (const [what, probe] of [
		['read', 'SELECT count(*) FROM public.webhook_events'],
		[
			'insert',
			`INSERT INTO public.webhook_events (event_id, event_type, job_id)
				VALUES ('${WEBHOOK_EVENT_ID}', 'job.succeeded', '${WEBHOOK_EVENT_ID}')`
		],
		['update', "UPDATE public.webhook_events SET event_type = 'x'"],
		['delete', 'DELETE FROM public.webhook_events'],
		['truncate', 'TRUNCATE public.webhook_events']
	]) {
		RLS_CASES.push({
			requiresSupabaseRoles: true,
			name: `${role} cannot ${what} webhook_events`,
			role,
			claim,
			probe,
			expect: 'error',
			errorCode: '42501'
		});
	}
}
RLS_CASES.push({
	name: 'webhook_events has row-level security enabled',
	role: 'postgres',
	claim: null,
	probe: "SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.webhook_events'::regclass",
	expect: 'true'
});

// audiokit_label_clients holds each label's sealed AudioKit key and webhook secret (EPSILON-102).
// Only the AudioKit routes read it, on the owner connection. No member of any label, owner or not,
// and no Data API role may read or change it, and RLS does not govern TRUNCATE, so the migration
// revokes the grants as well; these cases pin both.
const LABEL_CLIENT_ID = '88888888-8888-4888-8888-888888888888';
for (const [role, claim] of /** @type {[string, string | null][]} */ ([
	['anon', null],
	['authenticated', IDS.u1],
	['labelkit_app', IDS.u1],
	['labelkit_app', IDS.u4]
])) {
	for (const [what, probe] of [
		['read', 'SELECT count(*) FROM public.audiokit_label_clients'],
		[
			'insert',
			`INSERT INTO public.audiokit_label_clients (org_id, client_id, api_key_sealed, webhook_secret_sealed, status, sync_state)
				VALUES ('${IDS.orgA}', '${LABEL_CLIENT_ID}', 'x', 'x', 'active', 'synced')`
		],
		['update', "UPDATE public.audiokit_label_clients SET sync_state = 'x'"],
		['delete', 'DELETE FROM public.audiokit_label_clients'],
		['truncate', 'TRUNCATE public.audiokit_label_clients']
	]) {
		RLS_CASES.push({
			requiresSupabaseRoles: role === 'anon' || role === 'authenticated',
			name: `${role} (${claim ?? 'no session'}) cannot ${what} audiokit_label_clients`,
			role,
			claim,
			probe,
			expect: 'error',
			errorCode: '42501'
		});
	}
}
RLS_CASES.push({
	name: 'audiokit_label_clients has row-level security enabled',
	role: 'postgres',
	claim: null,
	probe:
		"SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.audiokit_label_clients'::regclass",
	expect: 'true'
});

// org_auth_senders holds a label's own sign-in sender domain and its sealed Resend key (EPSILON-146,
// migration 0033). The Send Email hook reads it only through the app_auth_email.org_brand_by_*
// functions. No member, no Data API role and not the hook's own role may touch the table itself.
for (const [role, claim] of /** @type {[string, string | null][]} */ ([
	['anon', null],
	['authenticated', IDS.u1],
	['labelkit_app', IDS.u1],
	['labelkit_app', IDS.u4],
	['labelkit_auth_email', null]
])) {
	for (const [what, probe] of [
		['read', 'SELECT count(*) FROM public.org_auth_senders'],
		[
			'insert',
			`INSERT INTO public.org_auth_senders (org_id, domain, resend_key_sealed)
				VALUES ('${IDS.orgA}', 'auth.example.test', 'x')`
		],
		['update', "UPDATE public.org_auth_senders SET resend_key_sealed = 'x'"],
		['delete', 'DELETE FROM public.org_auth_senders'],
		['truncate', 'TRUNCATE public.org_auth_senders']
	]) {
		RLS_CASES.push({
			requiresSupabaseRoles: role === 'anon' || role === 'authenticated',
			name: `${role} (${claim ?? 'no session'}) cannot ${what} org_auth_senders`,
			role,
			claim,
			probe,
			expect: 'error',
			errorCode: '42501'
		});
	}
}
RLS_CASES.push({
	name: 'org_auth_senders has row-level security enabled',
	role: 'postgres',
	claim: null,
	probe:
		"SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.org_auth_senders'::regclass",
	expect: 'true'
});

// label_sessions and label_handoffs back a person's session on a label's own domain (migration 0039,
// knowledge labelkit 0051). label-session.ts and the 0056 revocation trigger use owner privileges:
// no member, no Data API role and not the Send Email hook's role may touch either table.
for (const table of ['label_sessions', 'label_handoffs']) {
	for (const [role, claim] of /** @type {[string, string | null][]} */ ([
		['anon', null],
		['authenticated', IDS.u1],
		['labelkit_app', IDS.u1],
		['labelkit_app', IDS.u4],
		['labelkit_auth_email', null]
	])) {
		for (const [what, probe] of [
			['read', `SELECT count(*) FROM public.${table}`],
			[
				'insert',
				table === 'label_sessions'
					? `INSERT INTO public.label_sessions (id_hash, user_id, org_id, host, expires_at)
						VALUES (repeat('a', 64), '${IDS.u1}', '${IDS.orgA}', 'a.example.test', now())`
					: `INSERT INTO public.label_handoffs (ticket_hash, user_id, org_id, host, expires_at)
						VALUES (repeat('a', 64), '${IDS.u1}', '${IDS.orgA}', 'a.example.test', now())`
			],
			['update', `UPDATE public.${table} SET host = 'b.example.test'`],
			['delete', `DELETE FROM public.${table}`],
			['truncate', `TRUNCATE public.${table}`]
		]) {
			RLS_CASES.push({
				requiresSupabaseRoles: role === 'anon' || role === 'authenticated',
				name: `${role} (${claim ?? 'no session'}) cannot ${what} ${table}`,
				role,
				claim,
				probe,
				expect: 'error',
				errorCode: '42501'
			});
		}
	}
	RLS_CASES.push({
		name: `${table} has row-level security enabled`,
		role: 'postgres',
		claim: null,
		probe: `SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.${table}'::regclass`,
		expect: 'true'
	});
}

// A role with EXECUTE could attach this SECURITY DEFINER function to another table.
// Only the migration owner should be able to install the revocation triggers.
RLS_CASES.push({
	name: 'label session revocation is unavailable to application and API roles',
	role: 'postgres',
	claim: null,
	probe: `SELECT count(*) FROM pg_roles
		WHERE rolname IN ('anon', 'authenticated', 'service_role', 'labelkit_app', 'labelkit_auth_email')
		AND has_function_privilege(oid, 'app.end_label_access()', 'EXECUTE')`,
	expect: '0'
});

// Label sessions, step 2 (knowledge labelkit 0051, labelkit#258): a transaction pinned to one label
// sees that label only. app.is_member and app.has_role are false for every other org while
// app.pinned_org is set; an unset or EMPTY pin changes nothing. u7 belongs to both orgs.
const BOTH = ['owner', 'catalog_manager', 'rights_admin', 'viewer', 'agent'];
const allRoles = `ARRAY[${BOTH.map((r) => `'${r}'`).join(',')}]`;
/** @type {[string, string | undefined][]} */
const NOT_PINNED = [
	['no pin', undefined],
	['an empty pin', '']
];
for (const [what, pin] of NOT_PINNED) {
	for (const [name, probe, expect] of [
		["sees both orgs' labels", 'SELECT count(*) FROM labels', '2'],
		['sees both orgs', 'SELECT count(*) FROM orgs', '2'],
		['sees every membership of both orgs', 'SELECT count(*) FROM memberships', '6'],
		['is a member of A', `SELECT app.is_member('${IDS.orgA}')::text`, 'true'],
		['is a member of B', `SELECT app.is_member('${IDS.orgB}')::text`, 'true'],
		['holds a role in B', `SELECT app.has_role('${IDS.orgB}', ${allRoles})::text`, 'true'],
		['has no pin', "SELECT coalesce(app.pinned_org()::text, 'unset')", 'unset']
	]) {
		RLS_CASES.push({
			name: `pin: with ${what}, a member of two labels ${name} (behaviour unchanged)`,
			role: 'labelkit_app',
			claim: IDS.u7,
			pin,
			probe,
			expect
		});
	}
	RLS_CASES.push({
		name: `pin: with ${what}, a member may still write to either label (behaviour unchanged)`,
		role: 'labelkit_app',
		claim: IDS.u7,
		pin,
		probe: `WITH ins AS (
			INSERT INTO labels (id, org_id, name)
			VALUES ('${IDS.sneakLabel}', '${IDS.orgB}', 'second label') RETURNING 1
		) SELECT count(*) FROM ins`,
		expect: '1'
	});
}

for (const [pinned, other, otherName] of /** @type {const} */ ([
	[IDS.orgA, IDS.orgB, 'B'],
	[IDS.orgB, IDS.orgA, 'A']
])) {
	const mine = otherName === 'B' ? 'A' : 'B';
	/**
	 * @param {string} name
	 * @param {string} probe
	 * @param {string} expect
	 * @param {{ errorCode?: string; errorMatch?: string; setup?: string[]; probeAsOwner?: boolean }} [extra]
	 */
	const at = (name, probe, expect, extra = {}) =>
		RLS_CASES.push({
			name: `pin to ${mine}: ${name}`,
			role: 'labelkit_app',
			claim: IDS.u7,
			pin: pinned,
			probe,
			expect,
			...extra
		});
	at('app.pinned_org reads the pin', 'SELECT app.pinned_org()::text', pinned);
	at(`is_member is false for ${otherName}`, `SELECT app.is_member('${other}')::text`, 'false');
	at(`is_member stays true for ${mine}`, `SELECT app.is_member('${pinned}')::text`, 'true');
	at(
		`has_role is false for every role in ${otherName}`,
		`SELECT app.has_role('${other}', ${allRoles})::text`,
		'false'
	);
	for (const role of BOTH) {
		at(
			`has_role(${role}) is false in ${otherName}`,
			`SELECT app.has_role('${other}', ARRAY['${role}'])::text`,
			'false'
		);
	}
	at(
		`has_role stays true for the role held in ${mine}`,
		`SELECT app.has_role('${pinned}', ARRAY['catalog_manager'])::text`,
		'true'
	);
	at(`reads only ${mine}'s labels`, 'SELECT count(*) FROM labels', '1');
	at(
		`cannot read ${otherName}'s labels even by explicit org id`,
		`SELECT count(*) FROM labels WHERE org_id = '${other}'`,
		'0'
	);
	at(`reads only ${mine} in orgs`, 'SELECT count(*) FROM orgs', '1');
	// A has u1, u4 and u7; B has u2, u6 and u7. Unpinned, u7 reads all six.
	at(`reads only ${mine}'s memberships`, 'SELECT count(*) FROM memberships', '3');
	at(
		`cannot insert into ${otherName}, though a catalog manager there`,
		`INSERT INTO labels (id, org_id, name) VALUES ('${IDS.sneakLabel}', '${other}', 'sneaked in')`,
		'error',
		{ errorCode: '42501' }
	);
	at(
		`cannot update ${otherName}'s labels`,
		`WITH upd AS (UPDATE labels SET name = 'hijacked' WHERE org_id = '${other}' RETURNING 1)
			SELECT count(*) FROM upd`,
		'0'
	);
	at(
		`cannot delete ${otherName}'s labels`,
		`WITH del AS (DELETE FROM labels WHERE org_id = '${other}' RETURNING 1) SELECT count(*) FROM del`,
		'0'
	);
	at(
		`may still insert into ${mine}`,
		`WITH ins AS (
			INSERT INTO labels (id, org_id, name) VALUES ('${IDS.freshLabel}', '${pinned}', 'in the pinned label')
			RETURNING 1
		) SELECT count(*) FROM ins`,
		'1'
	);
	at(
		`app.authorize refuses ${otherName} as a non-member`,
		`SELECT app.authorize('${other}', '${IDS.freshLabel}', 'analysis')`,
		'error',
		{ errorCode: '42501', errorMatch: 'not allowed to request processing' }
	);
	at(
		`app.authorize still passes the role check for ${mine}`,
		`SELECT app.authorize('${pinned}', '${IDS.freshLabel}', 'analysis')`,
		'error',
		{ errorCode: 'P0002', errorMatch: 'recording not found' }
	);
	at(
		`app.complete_onboarding does not stamp ${otherName}'s membership`,
		`SELECT count(*) FROM memberships WHERE org_id = '${other}' AND onboarded_at IS NOT NULL`,
		'0',
		{ setup: [`SELECT app.complete_onboarding('${other}')`], probeAsOwner: true }
	);
	at(
		`app.complete_onboarding still stamps ${mine}'s membership`,
		`SELECT count(*) FROM memberships WHERE org_id = '${pinned}' AND onboarded_at IS NOT NULL`,
		'1',
		{ setup: [`SELECT app.complete_onboarding('${pinned}')`] }
	);
}

// A pin names one label. It never widens access: not for a non-member, not for an unrelated org.
RLS_CASES.push(
	{
		name: 'pin: a non-member pinned to A still reads nothing',
		role: 'labelkit_app',
		claim: IDS.u3,
		pin: IDS.orgA,
		probe: `SELECT app.is_member('${IDS.orgA}')::text`,
		expect: 'false'
	},
	{
		name: 'pin: a member of A only, pinned to B, reads nothing',
		role: 'labelkit_app',
		claim: IDS.u1,
		pin: IDS.orgB,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		name: 'pin: a pin to an org nobody belongs to hides both labels from a two-label member',
		role: 'labelkit_app',
		claim: IDS.u7,
		pin: IDS.pinOther,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	},
	{
		name: 'pin: an upper-case pin is the same org',
		role: 'labelkit_app',
		claim: IDS.u7,
		pin: IDS.orgA.toUpperCase(),
		probe: `SELECT app.is_member('${IDS.orgB}')::text`,
		expect: 'false'
	},
	{
		name: 'pin: no session claim and a pin still reads nothing (fail closed)',
		role: 'labelkit_app',
		claim: null,
		pin: IDS.orgA,
		probe: 'SELECT count(*) FROM labels',
		expect: '0'
	}
);

// Label invitations, step 1 (labelkit#288, migration 0044). An invitation is not a membership: the
// invited account reads its own row and a summary through app.my_org_invitations(), accepts or
// declines through functions that act for the signed-in account only, and an owner reads and
// withdraws their own org's pending invitations. Each case seeds on the owner connection, then acts
// as the case's role and claim.
const INV = {
	// u5 is invited to A as a viewer; u3 is invited to B as a catalog manager.
	toA: '1a000000-0000-4000-8000-0000000000a5',
	toB: '1b000000-0000-4000-8000-0000000000b3',
	// u5 is invited to A as an owner (last-owner cases).
	ownerToA: '1c000000-0000-4000-8000-0000000000c5'
};
/**
 * @param {string} claim the account the case then acts as
 * @param {string[]} [extra] statements run as that account after the seed
 */
const invited = (claim, extra = []) => [
	"SELECT set_config('role', 'postgres', true)",
	`INSERT INTO org_invitations (id, org_id, user_id, role, invited_by) VALUES
		('${INV.toA}', '${IDS.orgA}', '${IDS.u5}', 'viewer', '${IDS.u1}'),
		('${INV.toB}', '${IDS.orgB}', '${IDS.u3}', 'catalog_manager', '${IDS.u2}')`,
	`SELECT set_config('role', 'labelkit_app', true), set_config('request.jwt.claim.sub', '${claim}', true)`,
	...extra
];
/** @type {(name: string, claim: string, probe: string, expect: string, extra?: object) => unknown} */
const inv = (name, claim, probe, expect, extra = {}) =>
	RLS_CASES.push({
		name: `invitations: ${name}`,
		role: 'labelkit_app',
		claim,
		setup: invited(claim),
		probe,
		expect,
		...extra
	});
const countAs = (/** @type {string} */ what) => `SELECT count(*) FROM ${what}`;

inv('the invitee reads only their own row', IDS.u5, countAs('org_invitations'), '1');
inv(
	'the summary is label name, role and inviter, for the invitee only',
	IDS.u5,
	"SELECT label_name || ':' || role::text || ':' || invited_by::text FROM app.my_org_invitations()",
	`Alpha Records:viewer:${IDS.u1}`
);
inv(
	'the summary lists nothing for an account with no invitation',
	IDS.u1,
	countAs('app.my_org_invitations()'),
	'0'
);
inv('the invitee cannot read the org before accepting', IDS.u5, countAs('orgs'), '0');
inv('the invitee cannot read memberships before accepting', IDS.u5, countAs('memberships'), '0');
inv(
	'the invitee is not a member before accepting',
	IDS.u5,
	`SELECT app.is_member('${IDS.orgA}')::text`,
	'false'
);
inv(
	'the invitee cannot withdraw their own invitation',
	IDS.u5,
	`WITH d AS (DELETE FROM org_invitations WHERE id = '${INV.toA}' RETURNING 1) SELECT count(*) FROM d`,
	'0'
);
inv(
	'the invitee cannot invite anyone',
	IDS.u5,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u3}', 'viewer', '${IDS.u5}')`,
	'error',
	{ errorCode: '42501' }
);
inv(
	'an owner reads their own org’s pending invitations only',
	IDS.u1,
	countAs('org_invitations'),
	'1'
);
inv(
	'another label’s owner sees nothing of this org’s invitation',
	IDS.u2,
	`SELECT count(*) FROM org_invitations WHERE id = '${INV.toA}'`,
	'0'
);
inv(
	'another label’s owner cannot withdraw it',
	IDS.u2,
	`WITH d AS (DELETE FROM org_invitations WHERE id = '${INV.toA}' RETURNING 1) SELECT count(*) FROM d`,
	'0'
);
inv(
	'an owner withdraws their own org’s pending invitation',
	IDS.u1,
	`WITH d AS (DELETE FROM org_invitations WHERE id = '${INV.toA}' RETURNING 1) SELECT count(*) FROM d`,
	'1'
);
inv(
	'an owner cannot withdraw another org’s invitation',
	IDS.u1,
	`WITH d AS (DELETE FROM org_invitations WHERE id = '${INV.toB}' RETURNING 1) SELECT count(*) FROM d`,
	'0'
);
// The invite check answers owners of that org only (review of #298): nobody else can use it to learn
// who belongs to a label.
inv(
	'an owner can ask whether an account is in their own org',
	IDS.u1,
	`SELECT app.is_member_of_org_as('${IDS.orgA}', '${IDS.u4}')::text`,
	'true'
);
inv(
	'an owner asking about a non-member gets false',
	IDS.u1,
	`SELECT app.is_member_of_org_as('${IDS.orgA}', '${IDS.u3}')::text`,
	'false'
);
inv(
	'a non-owner member always gets false from the membership check',
	IDS.u4,
	`SELECT app.is_member_of_org_as('${IDS.orgA}', '${IDS.u1}')::text`,
	'false'
);
inv(
	'another label’s owner always gets false from the membership check',
	IDS.u2,
	`SELECT app.is_member_of_org_as('${IDS.orgA}', '${IDS.u1}')::text`,
	'false'
);
inv(
	'an account in no label always gets false from the membership check',
	IDS.u3,
	`SELECT app.is_member_of_org_as('${IDS.orgA}', '${IDS.u1}')::text`,
	'false'
);
inv(
	'an owner invites into their own org',
	IDS.u1,
	`WITH ins AS (
		INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u3}', 'viewer', '${IDS.u1}') RETURNING 1
	) SELECT count(*) FROM ins`,
	'1'
);
inv(
	'an owner cannot invite into another org',
	IDS.u1,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgB}', '${IDS.u5}', 'viewer', '${IDS.u1}')`,
	'error',
	{ errorCode: '42501' }
);
inv(
	'an owner cannot invite as someone else',
	IDS.u1,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u3}', 'viewer', '${IDS.u2}')`,
	'error',
	{ errorCode: '42501' }
);
inv(
	'an owner cannot invite an existing member',
	IDS.u1,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u4}', 'viewer', '${IDS.u1}')`,
	'error',
	{ errorCode: '42501' }
);
inv(
	'an invitation cannot carry the agent role',
	IDS.u1,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u3}', 'agent', '${IDS.u1}')`,
	'error',
	{ errorCode: '23514' }
);
inv(
	'an account is invited to an org once',
	IDS.u1,
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		VALUES ('${IDS.orgA}', '${IDS.u5}', 'owner', '${IDS.u1}')`,
	'error',
	{ errorCode: '23505' }
);

/** The owner connection's view after the setup ran as the invited account. */
const afterAs = (
	/** @type {string} */ claim,
	/** @type {string[]} */ steps,
	/** @type {string} */ probe
) => ({
	claim,
	setup: invited(claim, steps),
	probeAsOwner: true,
	probe
});
const accept = (/** @type {string} */ id) => `SELECT app.accept_org_invitation('${id}')`;
const decline = (/** @type {string} */ id) => `SELECT app.decline_org_invitation('${id}')`;
const state = (/** @type {string} */ org, /** @type {string} */ user, /** @type {string} */ id) =>
	`SELECT (SELECT count(*) FROM memberships WHERE org_id = '${org}' AND user_id = '${user}')::text
		|| ':' || coalesce((SELECT role::text FROM memberships WHERE org_id = '${org}' AND user_id = '${user}'), '-')
		|| ':' || (SELECT count(*) FROM org_invitations WHERE id = '${id}')::text`;
for (const [name, c, expect] of /** @type {[string, ReturnType<typeof afterAs>, string][]} */ ([
	[
		'accept makes exactly one membership with the invited role and removes the invitation',
		afterAs(IDS.u5, [accept(INV.toA)], state(IDS.orgA, IDS.u5, INV.toA)),
		'1:viewer:0'
	],
	[
		'accept keeps the role it was given, not a default',
		afterAs(IDS.u3, [accept(INV.toB)], state(IDS.orgB, IDS.u3, INV.toB)),
		'1:catalog_manager:0'
	],
	[
		'accepting twice adds nothing',
		afterAs(IDS.u5, [accept(INV.toA), accept(INV.toA)], state(IDS.orgA, IDS.u5, INV.toA)),
		'1:viewer:0'
	],
	[
		'accepting someone else’s invitation does nothing',
		afterAs(IDS.u3, [accept(INV.toA)], state(IDS.orgA, IDS.u3, INV.toA)),
		'0:-:1'
	],
	[
		'an owner cannot accept for the invitee',
		afterAs(IDS.u1, [accept(INV.toA)], state(IDS.orgA, IDS.u5, INV.toA)),
		'0:-:1'
	],
	[
		'accepting an unknown invitation does nothing',
		afterAs(
			IDS.u5,
			[accept('00000000-0000-4000-8000-000000000000')],
			state(IDS.orgA, IDS.u5, INV.toA)
		),
		'0:-:1'
	],
	[
		'decline removes the invitation and makes no membership',
		afterAs(IDS.u5, [decline(INV.toA)], state(IDS.orgA, IDS.u5, INV.toA)),
		'0:-:0'
	],
	[
		'declining someone else’s invitation does nothing',
		afterAs(IDS.u3, [decline(INV.toA)], state(IDS.orgA, IDS.u5, INV.toA)),
		'0:-:1'
	],
	[
		'accept and decline are audited without an address',
		afterAs(
			IDS.u5,
			[accept(INV.toA)],
			`SELECT action || ':' || actor_id || ':' || (after::text !~ '@')::text FROM audit_log WHERE entity = 'org_invitation' AND entity_id = '${INV.toA}'`
		),
		`invitation_accept:${IDS.u5}:true`
	]
])) {
	RLS_CASES.push({
		name: `invitations: ${name}`,
		role: 'labelkit_app',
		...c,
		expect
	});
}
RLS_CASES.push(
	{
		name: 'invitations: a second accept reports nothing joined',
		role: 'labelkit_app',
		claim: IDS.u5,
		setup: invited(IDS.u5, [accept(INV.toA)]),
		probe: `${accept(INV.toA)}::text`,
		expect: 'false'
	},
	{
		name: 'invitations: a signed-out request cannot accept',
		role: 'labelkit_app',
		claim: null,
		setup: [
			...invited(IDS.u5).slice(0, 2),
			"SELECT set_config('role', 'labelkit_app', true), set_config('request.jwt.claim.sub', '', true)"
		],
		probe: `${accept(INV.toA)}::text`,
		expect: 'false'
	},
	{
		name: 'invitations: accepting a non-owner invitation leaves the last-owner rule in force',
		role: 'labelkit_app',
		...afterAs(
			IDS.u5,
			[accept(INV.toA)],
			`DELETE FROM memberships WHERE org_id = '${IDS.orgA}' AND user_id = '${IDS.u1}'`
		),
		expect: 'error',
		errorCode: '23514',
		errorMatch: 'at least one owner'
	},
	{
		name: 'invitations: an owner invitation, once accepted, makes a second owner',
		role: 'labelkit_app',
		claim: IDS.u5,
		setup: [
			...invited(IDS.u5),
			"SELECT set_config('role', 'postgres', true)",
			`UPDATE org_invitations SET role = 'owner' WHERE id = '${INV.toA}'`,
			`SELECT set_config('role', 'labelkit_app', true)`,
			accept(INV.toA)
		],
		probeAsOwner: true,
		probe: `SELECT count(*) FROM memberships WHERE org_id = '${IDS.orgA}' AND role = 'owner'`,
		expect: '2'
	},
	{
		name: 'invitations: a pinned session sees only its own label’s invitations',
		role: 'labelkit_app',
		claim: IDS.u5,
		pin: IDS.orgB,
		setup: invited(IDS.u5),
		probe: `SELECT (SELECT count(*) FROM org_invitations)::text || ':' || (SELECT count(*) FROM app.my_org_invitations())::text`,
		expect: '0:0'
	},
	{
		name: 'invitations: authenticated has no rights on the table',
		role: 'authenticated',
		claim: IDS.u5,
		requiresSupabaseRoles: true,
		probe: countAs('org_invitations'),
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'invitations: authenticated cannot call accept',
		role: 'authenticated',
		claim: IDS.u5,
		requiresSupabaseRoles: true,
		probe: accept(INV.toA),
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'invitations: org_invitations has row-level security enabled',
		role: 'postgres',
		claim: null,
		probe:
			"SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.org_invitations'::regclass",
		expect: 'true'
	}
);

// The audit of every place that reads `memberships` directly (labelkit#258, step 2). Only the
// functions below do; no policy does. A new one fails here until it is read, and either made to honour
// app.pinned_org or listed with the reason it need not. accept_org_invitation honours it;
// is_member_of_org_as answers owners of the org only, through has_role (which honours the pin).
// end_label_access (0056) names memberships to identify the triggering table. It never
// queries memberships or grants access. It only revokes credentials for the OLD row
// of an already authorised mutation, including owner operations without an app pin.
RLS_CASES.push(
	{
		name: 'audit: no policy reads memberships directly',
		role: 'postgres',
		claim: null,
		probe: `SELECT count(*) FROM pg_policies
			WHERE qual ILIKE '%memberships%' OR with_check ILIKE '%memberships%'`,
		expect: '0'
	},
	{
		name: 'audit: every policy on a public table reaches orgs only through is_member, has_role or can_catalog_create',
		role: 'postgres',
		claim: null,
		probe: `SELECT count(*) FROM pg_policies
			WHERE schemaname = 'public'
			AND NOT (coalesce(qual, '') || ' ' || coalesce(with_check, '') ~ 'app\\.(is_member|has_role|can_catalog_create)')`,
		expect: '0'
	},
	{
		name: 'audit: the functions that read memberships directly are the audited ones',
		role: 'postgres',
		claim: null,
		probe: `SELECT string_agg(p.proname, ',' ORDER BY p.proname)
			FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
			WHERE n.nspname = 'app' AND p.prokind = 'f' AND p.prosrc ILIKE '%memberships%'`,
		expect:
			'accept_org_invitation,authorize,change_sender,complete_onboarding,create_api_key,create_org,end_label_access,has_role,is_member,is_member_of_org_as,keep_one_owner,purge_org,revoke_api_key'
	}
);

// Approval inbox, step 1 (labelkit#281, migration 0047): a label's members read its proposed changes,
// writers propose as themselves and only as pending, and only approvers may decide. Each
// case seeds on the owner connection, then acts as the case's role and claim.
const PROP = {
	inA: '1d000000-0000-4000-8000-0000000000a1',
	inB: '1e000000-0000-4000-8000-0000000000b1'
};
/** @param {string} claim */
const proposals = (claim) => [
	"SELECT set_config('role', 'postgres', true)",
	`INSERT INTO proposed_changes (id, org_id, entity, entity_id, before, after, risk, proposed_by, proposed_by_kind) VALUES
		('${PROP.inA}', '${IDS.orgA}', 'release', 'r-a', '{"title":"A"}', '{"title":"A2"}', 'low', '${IDS.u1}', 'user'),
		('${PROP.inB}', '${IDS.orgB}', 'release', 'r-b', '{"title":"B"}', '{"title":"B2"}', 'low', '${IDS.u2}', 'user')`,
	`SELECT set_config('role', 'labelkit_app', true), set_config('request.jwt.claim.sub', '${claim}', true)`
];
/** @type {(name: string, claim: string, probe: string, expect: string, extra?: object) => unknown} */
const prop = (name, claim, probe, expect, extra = {}) =>
	RLS_CASES.push({
		name: `proposals: ${name}`,
		role: 'labelkit_app',
		claim,
		setup: proposals(claim),
		probe,
		expect,
		...extra
	});
/** @param {string} org @param {string} by @param {string} [more] */
const propose = (org, by, more = '') =>
	`INSERT INTO proposed_changes (id, org_id, entity, entity_id, before, after, risk, proposed_by, proposed_by_kind${more ? ', ' + more.split('=')[0] : ''})
		VALUES (gen_random_uuid(), '${org}', 'release', 'r-new', '{"title":"x"}', '{"title":"y"}', 'low', '${by}', 'user'${more ? ', ' + more.split('=')[1] : ''})`;

prop('an owner reads their own label only', IDS.u1, countAs('proposed_changes'), '1');
prop('a viewer reads their label', IDS.u4, countAs('proposed_changes'), '1');
prop('another label sees only its own', IDS.u2, countAs('proposed_changes'), '1');
prop('an account in no label sees nothing', IDS.u3, countAs('proposed_changes'), '0');
prop(
	'a session pinned to one label sees that label only',
	IDS.u7,
	`SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '') FROM proposed_changes`,
	PROP.inA,
	{
		pin: IDS.orgA
	}
);
prop(
	'an owner proposes in their label as themselves',
	IDS.u1,
	`WITH ins AS (${propose(IDS.orgA, IDS.u1)} RETURNING 1) SELECT count(*) FROM ins`,
	'1'
);
prop('a viewer cannot propose', IDS.u4, propose(IDS.orgA, IDS.u4), 'error', { errorCode: '42501' });
prop('no one proposes in another label', IDS.u1, propose(IDS.orgB, IDS.u1), 'error', {
	errorCode: '42501'
});
prop('no one proposes as someone else', IDS.u1, propose(IDS.orgA, IDS.u2), 'error', {
	errorCode: '42501'
});
prop(
	'a proposal cannot be inserted already decided',
	IDS.u1,
	propose(IDS.orgA, IDS.u1, "status='accepted'"),
	'error',
	{ errorCode: '42501' }
);
prop(
	'cannot accept unversioned proposals',
	IDS.u1,
	`UPDATE proposed_changes SET status = 'accepted', decided_at = now(), decided_by = '${IDS.u1}'`,
	'error',
	{ errorCode: '42501' }
);
const rejectProposal = (by = IDS.u1) =>
	`UPDATE proposed_changes SET status='rejected',decided_by='${by}',decided_at=now() WHERE id='${PROP.inA}'`;
prop(
	'owner rejects once',
	IDS.u1,
	`WITH changed AS (${rejectProposal()} RETURNING 1) SELECT count(*) FROM changed`,
	'1'
);
prop('owner cannot forge reviewer', IDS.u1, rejectProposal(IDS.u2), 'error', {
	errorCode: '42501'
});
prop('payload stays immutable', IDS.u1, `UPDATE proposed_changes SET reason='new'`, 'error', {
	errorCode: '42501'
});
for (const user of [IDS.u2, IDS.u4]) {
	prop(
		`non-approver cannot decide ${user}`,
		user,
		`WITH changed AS (${rejectProposal(user)} RETURNING 1) SELECT count(*) FROM changed`,
		'0'
	);
}
prop('an owner cannot delete a proposal', IDS.u1, 'DELETE FROM proposed_changes', 'error', {
	errorCode: '42501'
});
RLS_CASES.push({
	name: 'proposals: proposed_changes has row-level security enabled',
	role: 'postgres',
	claim: null,
	probe:
		"SELECT relrowsecurity::text FROM pg_class WHERE oid = 'public.proposed_changes'::regclass",
	expect: 'true'
});
// The request limiter and the invitation cap (labelkit#292, migration 0046). The cap is a trigger on
// org_invitations, so it holds for any code that inserts invitations as an account. A refusal's retry
// time is what is left of the 24-hour window, measured from the limiter's own clock reading.
const asAccount = (/** @type {string} */ claim) =>
	`SELECT set_config('role', 'labelkit_app', true), set_config('request.jwt.claim.sub', '${claim}', true)`;
const inviteMany = (/** @type {string} */ org, /** @type {string} */ by, /** @type {number} */ n) =>
	`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
		SELECT '${org}', gen_random_uuid(), 'viewer', '${by}' FROM generate_series(1, ${n})`;
const asOwnerRole = "SELECT set_config('role', 'postgres', true)";
// Runs a statement that is expected to be refused, keeping the transaction alive afterwards.
const tryRefused = (/** @type {string} */ statement) =>
	`DO $$ BEGIN
		BEGIN ${statement}; EXCEPTION WHEN SQLSTATE '42501' OR SQLSTATE 'LK429' THEN NULL; END;
	END $$`;
const bucketHits = (/** @type {string} */ org) =>
	`SELECT coalesce((SELECT hits FROM request_limits WHERE bucket = 'invite:${org}'), 0)::text`;
const DUP_USER = '99999999-9999-4999-8999-999999999999';
// The retry time is read from a running clock, so these cases allow up to a minute of runner delay.
RLS_CASES.push(
	{
		name: 'request limits: an owner sends 20 invitations in a day',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 20)],
		probe: `SELECT count(*) FROM org_invitations WHERE org_id = '${IDS.orgA}'`,
		expect: '20'
	},
	{
		name: 'request limits: owner inserts are counted, one hit per invitation',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 20), asOwnerRole],
		probe: bucketHits(IDS.orgA),
		expect: '20'
	},
	{
		name: 'request limits: the 21st invitation is refused and says when to retry',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 20)],
		probe: inviteMany(IDS.orgA, IDS.u1, 1),
		expect: 'error',
		errorCode: 'LK429',
		errorMatch: '(^|\\s)rate_limited retry_after=(86400|863[4-9]\\d)$'
	},
	{
		name: 'request limits: another label is not affected by a full one',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 20), asAccount(IDS.u2)],
		probe: `WITH ins AS (${inviteMany(IDS.orgB, IDS.u2, 1)} RETURNING 1) SELECT count(*) FROM ins`,
		expect: '1'
	},
	{
		name: 'request limits: the window resets once 24 hours have passed',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 20),
			asOwnerRole,
			`UPDATE request_limits SET window_start = now() - interval '25 hours' WHERE bucket = 'invite:${IDS.orgA}'`,
			asAccount(IDS.u1)
		],
		probe: `WITH ins AS (${inviteMany(IDS.orgA, IDS.u1, 1)} RETURNING 1) SELECT count(*) FROM ins`,
		expect: '1'
	},
	{
		name: 'request limits: the retry time is what is left of the window',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 20),
			asOwnerRole,
			`UPDATE request_limits SET window_start = now() - interval '23 hours' WHERE bucket = 'invite:${IDS.orgA}'`,
			asAccount(IDS.u1)
		],
		probe: inviteMany(IDS.orgA, IDS.u1, 1),
		expect: 'error',
		errorCode: 'LK429',
		errorMatch: '(^|\\s)rate_limited retry_after=(3600|35[4-9]\\d)$'
	},
	{
		name: 'request limits: a refused invitation is not counted',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 20), tryRefused(inviteMany(IDS.orgA, IDS.u1, 1))],
		probe: bucketHits(IDS.orgA),
		expect: '20',
		probeAsOwner: true
	},
	{
		name: 'request limits: an invitation skipped on conflict does not use a hit',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 19),
			`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
				VALUES ('${IDS.orgA}', '${DUP_USER}', 'viewer', '${IDS.u1}')`,
			`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
				SELECT '${IDS.orgA}', '${DUP_USER}', 'viewer', '${IDS.u1}' FROM generate_series(1, 5)
				ON CONFLICT (org_id, user_id) DO NOTHING`
		],
		probe: bucketHits(IDS.orgA),
		expect: '20',
		probeAsOwner: true
	},
	{
		name: 'request limits: a genuinely new invitation is still refused at the cap after skipped ones',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 19),
			`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
				VALUES ('${IDS.orgA}', '${DUP_USER}', 'viewer', '${IDS.u1}')`,
			`INSERT INTO org_invitations (org_id, user_id, role, invited_by)
				VALUES ('${IDS.orgA}', '${DUP_USER}', 'viewer', '${IDS.u1}')
				ON CONFLICT (org_id, user_id) DO NOTHING`
		],
		probe: inviteMany(IDS.orgA, IDS.u1, 1),
		expect: 'error',
		errorCode: 'LK429',
		errorMatch: '(^|\\s)rate_limited retry_after=\\d+$'
	},
	{
		name: 'request limits: someone outside the label cannot spend its allowance',
		role: 'labelkit_app',
		claim: IDS.u1,
		// The label's owner fills its bucket first, then another label's owner probes it.
		setup: [inviteMany(IDS.orgA, IDS.u1, 20), asAccount(IDS.u2)],
		probe: inviteMany(IDS.orgA, IDS.u2, 1),
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'request limits: an outsider’s refused insert leaves the bucket as it was',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 20),
			asAccount(IDS.u2),
			tryRefused(inviteMany(IDS.orgA, IDS.u2, 1))
		],
		probe: bucketHits(IDS.orgA),
		expect: '20',
		probeAsOwner: true
	},
	{
		name: 'request limits: an outsider’s refused insert does not open a bucket',
		role: 'labelkit_app',
		claim: IDS.u2,
		setup: [tryRefused(inviteMany(IDS.orgA, IDS.u2, 1))],
		probe: bucketHits(IDS.orgA),
		expect: '0',
		probeAsOwner: true
	},
	{
		name: 'request limits: the app role cannot call the counter directly',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [],
		probe: `SELECT app.hit_rate_limit('invite:${IDS.orgA}', 1000, interval '24 hours')`,
		expect: 'error',
		errorCode: '42501',
		errorMatch: 'permission denied'
	},
	{
		name: 'request limits: a refused direct call changes no bucket',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [
			inviteMany(IDS.orgA, IDS.u1, 3),
			tryRefused(`SELECT app.hit_rate_limit('invite:${IDS.orgA}', 1000, interval '24 hours')`),
			tryRefused(`SELECT app.hit_rate_limit('invite:${IDS.orgB}', 1000, interval '24 hours')`)
		],
		probe: `SELECT ${bucketHits(IDS.orgA).slice(7)} || ':' || ${bucketHits(IDS.orgB).slice(7)}`,
		expect: '3:0',
		probeAsOwner: true
	},
	{
		name: 'request limits: the limiter table is not readable by the app role',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [inviteMany(IDS.orgA, IDS.u1, 1)],
		probe: 'SELECT count(*) FROM request_limits',
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'request limits: the limiter table is not writable by the app role',
		role: 'labelkit_app',
		claim: IDS.u1,
		setup: [],
		probe: `UPDATE request_limits SET hits = 1`,
		expect: 'error',
		errorCode: '42501'
	},
	{
		name: 'request limits: the counter allows a hit under the cap and refuses over it',
		role: 'postgres',
		claim: null,
		setup: [
			"SELECT app.hit_rate_limit('probe', 2, interval '1 hour')",
			"SELECT app.hit_rate_limit('probe', 2, interval '1 hour')"
		],
		probe: "SELECT (app.hit_rate_limit('probe', 2, interval '1 hour') BETWEEN 3540 AND 3600)::text",
		expect: 'true'
	},
	{
		name: 'request limits: the counter rejects a nonsense cap',
		role: 'postgres',
		claim: null,
		setup: [],
		probe: "SELECT app.hit_rate_limit('probe', 0, interval '1 hour')",
		expect: 'error',
		errorCode: '22023'
	}
);

// Promote (knowledge labelkit 0070, migration 0048). The Mac app reaches these tables through
// Supabase's API as `authenticated`: members read their label's accounts and posts, every change
// goes through a promote_* function that checks the caller's role, and tokens are out of reach.
const PROMO = {
	accA: 'aa000000-0000-4000-8000-0000000000a1',
	accB: 'bb000000-0000-4000-8000-0000000000b1',
	postA: 'ac000000-0000-4000-8000-0000000000a2',
	// Media names are <org>/<uuid>.<ext>, the name the Mac app gives an upload.
	file: '0f000000-0000-4000-8000-0000000000f1'
};
/** @param {string} claim */
const promoteSeed = (claim) => [
	"SELECT set_config('role', 'postgres', true)",
	`INSERT INTO promote_accounts (id, org_id, platform, external_id, handle, connected_by) VALUES
		('${PROMO.accA}', '${IDS.orgA}', 'instagram', 'ig-a', 'label_a', '${IDS.u1}'),
		('${PROMO.accB}', '${IDS.orgB}', 'tiktok', 'tt-b', 'label_b', '${IDS.u2}')`,
	`INSERT INTO promote_posts (id, org_id, account_id, kind, caption, media_path, scheduled_at, created_by, updated_at)
		VALUES ('${PROMO.postA}', '${IDS.orgA}', '${PROMO.accA}', 'reel', 'out now', '${IDS.orgA}/${PROMO.file}.mp4', now(), '${IDS.u1}', '2026-01-01T10:00:00.123456Z')`,
	`SELECT set_config('role', 'authenticated', true), set_config('request.jwt.claim.sub', '${claim}', true)`
];
/** @type {(name: string, claim: string, probe: string, expect: string, extra?: object) => unknown} */
const promo = (name, claim, probe, expect, extra = {}) =>
	RLS_CASES.push({
		requiresSupabaseRoles: true,
		name: `promote: ${name}`,
		role: 'authenticated',
		claim,
		setup: promoteSeed(claim),
		probe,
		expect,
		...extra
	});
/** @param {string} org @param {string} account @param {string} folder @param {string} [kind] @param {string} [file] */
const savePost = (org, account, folder, kind = 'reel', file = `${PROMO.file}.mp4`) =>
	`SELECT promote_save_post(NULL, '${org}', '${account}', '${kind}', 'x', '${folder}/${file}', now(), NULL) IS NOT NULL`;

promo(
	'an owner reads their label’s posts and accounts',
	IDS.u1,
	`SELECT (SELECT count(*) FROM promote_posts) || '/' || (SELECT count(*) FROM promote_accounts)`,
	'1/1'
);
promo('a viewer reads their label’s posts', IDS.u4, countAs('promote_posts'), '1');
promo(
	'another label sees only its own',
	IDS.u2,
	`SELECT (SELECT count(*) FROM promote_posts) || '/' || (SELECT count(*) FROM promote_accounts)`,
	'0/1'
);
promo('an account in no label sees nothing', IDS.u3, countAs('promote_accounts'), '0');
promo(
	'an owner saves a draft through the function',
	IDS.u1,
	savePost(IDS.orgA, PROMO.accA, IDS.orgA),
	'true'
);
promo('a viewer cannot save a draft', IDS.u4, savePost(IDS.orgA, PROMO.accA, IDS.orgA), 'error', {
	errorCode: '42501'
});
promo(
	'no one saves into another label',
	IDS.u1,
	savePost(IDS.orgB, PROMO.accB, IDS.orgB),
	'error',
	{
		errorCode: '42501'
	}
);
promo(
	'media outside the label’s folder is refused',
	IDS.u1,
	savePost(IDS.orgA, PROMO.accA, IDS.orgB),
	'error',
	{
		errorCode: '22023'
	}
);
promo(
	'another label’s account cannot be used',
	IDS.u1,
	savePost(IDS.orgA, PROMO.accB, IDS.orgA, 'video'),
	'error',
	{
		errorCode: '22023',
		errorMatch: 'unknown account'
	}
);
promo(
	'a path that climbs out of the label’s folder is refused',
	IDS.u1,
	savePost(IDS.orgA, PROMO.accA, IDS.orgA, 'reel', `../${IDS.orgB}/${PROMO.file}.mp4`),
	'error',
	{
		errorCode: '22023',
		errorMatch: 'uploaded to the label'
	}
);
promo(
	'a direct insert is refused (no write policy)',
	IDS.u1,
	`INSERT INTO promote_posts (org_id, account_id, kind, media_path, scheduled_at, created_by)
		VALUES ('${IDS.orgA}', '${PROMO.accA}', 'reel', '${IDS.orgA}/c.mp4', now(), '${IDS.u1}')`,
	'error',
	{
		errorCode: '42501'
	}
);
promo(
	'a direct update changes nothing',
	IDS.u1,
	`WITH u AS (UPDATE promote_posts SET status = 'published' RETURNING 1) SELECT count(*) FROM u`,
	'0'
);
promo(
	'an owner approves a draft',
	IDS.u1,
	`SELECT status::text FROM promote_posts WHERE id = '${PROMO.postA}'`,
	'approved',
	{
		setup: [...promoteSeed(IDS.u1), `SELECT promote_approve_post('${PROMO.postA}')`]
	}
);
promo('a viewer cannot approve', IDS.u4, `SELECT promote_approve_post('${PROMO.postA}')`, 'error', {
	errorCode: '42501'
});
const approveReviewed = `SELECT promote_approve_reviewed_post('${PROMO.postA}', '2026-01-01T10:00:00.123456Z')`;
const editReviewed = `SELECT promote_save_post('${PROMO.postA}', '${IDS.orgA}', '${PROMO.accA}', 'reel', 'edited', '${IDS.orgA}/${PROMO.file}.mp4', now(), NULL)`;
promo('an edit invalidates an open approval dialog', IDS.u1, approveReviewed, 'error', {
	setup: [...promoteSeed(IDS.u1), editReviewed],
	errorCode: '55000'
});
promo(
	'editing an approved post requires fresh approval',
	IDS.u1,
	`SELECT count(*) FROM promote_posts WHERE id = '${PROMO.postA}' AND status = 'draft'
		AND approved_at IS NULL AND approved_by IS NULL AND caption = 'edited'`,
	'1',
	{ setup: [...promoteSeed(IDS.u1), approveReviewed, editReviewed] }
);
promo('a viewer cannot approve a reviewed draft', IDS.u4, approveReviewed, 'error', {
	errorCode: '42501'
});
promo('another label cannot approve a reviewed draft', IDS.u2, approveReviewed, 'error', {
	errorCode: '42501'
});
promo('tokens are out of reach', IDS.u1, countAs('promote_tokens'), 'error', {
	errorCode: '42501'
});
promo(
	'the publisher’s functions are out of reach',
	IDS.u1,
	'SELECT count(*) FROM promote_claim_next()',
	'error',
	{
		errorCode: '42501'
	}
);
