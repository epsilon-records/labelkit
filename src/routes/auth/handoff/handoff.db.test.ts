import { readFileSync } from 'node:fs';
import { createClient } from '@supabase/supabase-js';
import type { Cookies } from '@sveltejs/kit';
import { DEFAULT_BRAND } from '#lib/server/branding.js';
import { labelSessionUser } from '#lib/server/label-host.js';
import { count, eq, sql } from 'drizzle-orm';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { labelHandoffs, labelSessions, memberships, orgs } from '#lib/server/db/schema.js';
import { landOnLabel } from '#lib/server/label-landing.js';
import { scopedTo } from '#lib/server/db/scoped.js';
import { createTestDb } from '#lib/server/test-db.js';
import {
	resolveLabelSession,
	mintHandoff,
	exchangeHandoff,
	sha256
} from '#lib/server/label-session.js';
import { GET as go } from '../../go/[host]/+server';
import { GET as handoff } from './+server';

// The two routes end to end against a real database: /go/[host] mints a ticket for a member, and
// /auth/handoff on the label's host spends it once. Single use, the 60-second expiry, the host and
// the person are enforced by the database in label-session.ts (label-session.db.test.ts covers the
// module); these tests go through the routes, so a route that skipped a check would fail here.
type TestDb = Awaited<ReturnType<typeof createTestDb>>['db'];
const holder = vi.hoisted((): { db?: TestDb; enabled: boolean } => ({ enabled: true }));
vi.mock('#lib/server/db/client.js', () => ({ db: () => holder.db }));
vi.mock('#lib/server/label-sessions-env.js', () => ({
	labelSessionsEnabled: () => holder.enabled
}));

const MEMBER = '00000000-0000-7000-8000-0000000000c1';
const OTHER = '00000000-0000-7000-8000-0000000000c2';
const HOST_A = 'music.example.test';
const HOST_B = 'other.example.test';
const T0 = new Date('2026-11-26T08:00:00Z');

describe('label handoff routes (database)', () => {
	let db: TestDb;
	let orgA: string;
	let orgB: string;

	beforeAll(async () => {
		({ db } = await createTestDb());
		holder.db = db;
		[{ id: orgA }] = await db
			.insert(orgs)
			.values({ name: 'Music', slug: 'music', customDomain: HOST_A, domainStatus: 'active' })
			.returning();
		[{ id: orgB }] = await db
			.insert(orgs)
			.values({ name: 'Other', slug: 'other', customDomain: HOST_B, domainStatus: 'active' })
			.returning();
		await db.insert(memberships).values([
			{
				orgId: orgA,
				userId: MEMBER,
				role: 'catalog_manager',
				onboardedAt: new Date('2026-11-26T08:00:00Z')
			},
			{
				orgId: orgB,
				userId: MEMBER,
				role: 'viewer',
				onboardedAt: new Date('2026-11-26T08:00:00Z')
			},
			{ orgId: orgB, userId: OTHER, role: 'owner', onboardedAt: new Date('2026-11-26T08:00:00Z') }
		]);
	});

	beforeEach(() => {
		// Only Date is faked: the database driver needs its real timers.
		vi.useFakeTimers({ toFake: ['Date'] });
		vi.setSystemTime(T0);
	});
	afterEach(() => vi.useRealTimers());

	const asMember = (userId: string, orgIds: string[]) => ({
		user: { id: userId },
		memberships: orgIds.map((orgId) => ({
			orgId,
			orgName: 'x',
			role: 'viewer',
			onboardedAt: new Date('2026-11-26T08:00:00Z')
		}))
	});

	/** Run /go as a signed-in person and return the ticket from the redirect. */
	async function ticketFor(host: string, userId = MEMBER, orgIds = [orgA, orgB]) {
		const res = await go({
			url: new URL('https://labelkit.co/go/'),
			params: { host },
			locals: asMember(userId, orgIds)
		} as never);
		expect(res.status).toBe(303);
		const location = new URL(res.headers.get('location') as string);
		expect(location.origin).toBe(`https://${host}`);
		expect(location.pathname).toBe('/auth/handoff');
		return location.searchParams.get('t') as string;
	}

	/** Open /auth/handoff on `host` with `ticket`: the redirect, and the cookie it set, if any. */
	async function open(host: string, ticket: string) {
		const set = vi.fn();
		const res = await handoff({
			url: new URL(`https://${host}/auth/handoff?t=${encodeURIComponent(ticket)}`),
			cookies: { set }
		} as never);
		return {
			location: res.headers.get('location'),
			cookie: set.mock.calls[0]?.[1] as string | undefined
		};
	}

	const sessions = async () => (await db.select({ n: count() }).from(labelSessions))[0].n;
	const tickets = async () => (await db.select({ n: count() }).from(labelHandoffs))[0].n;

	it('upgrades existing sessions and tickets with routing off and on (0056)', async () => {
		// Isolate the pre-upgrade state in a disposable copy. 0056 adds only these
		// three triggers and their function, so undo just those objects before seeding.
		const { db: prior, client } = await createTestDb();
		await client`DROP TRIGGER end_removed_member_access ON public.memberships`;
		await client`DROP TRIGGER end_changed_member_access ON public.memberships`;
		await client`DROP TRIGGER end_changed_label_access ON public.orgs`;
		await client`DROP FUNCTION app.end_label_access()`;
		const [{ id: orgId }] = await prior
			.insert(orgs)
			.values({ name: 'Upgrade', slug: 'upgrade', customDomain: HOST_A, domainStatus: 'active' })
			.returning();
		await prior
			.insert(memberships)
			.values({ userId: MEMBER, orgId, role: 'viewer', onboardedAt: T0 });
		const input = { userId: MEMBER, orgId, host: HOST_A };
		const session = await exchangeHandoff(prior, {
			ticket: await mintHandoff(prior, input),
			host: HOST_A
		});
		if (!session) throw new Error('Expected pre-upgrade session');
		const pending = await mintHandoff(prior, input);
		const resolve = () =>
			resolveLabelSession(prior, { sessionId: session.sessionId, host: HOST_A });
		const migration = readFileSync('drizzle/0056_label_session_revocation.sql', 'utf8');
		await prior.transaction(async (tx) => {
			for (const statement of migration.split('--> statement-breakpoint'))
				await tx.execute(sql.raw(statement));
		});
		holder.db = prior;
		try {
			holder.enabled = false;
			expect(await open(HOST_A, pending)).toEqual({
				location: '/login?link=invalid',
				cookie: undefined
			});
			await prior.update(orgs).set({ displayName: 'Updated' }).where(eq(orgs.id, orgId));
			expect(await resolve()).toMatchObject({ orgId });
			holder.enabled = true;
			const exchanged = await open(HOST_A, pending);
			expect(exchanged.location).toBe('/?signed-in');
			expect((await open(HOST_A, pending)).cookie).toBeUndefined();
			expect(await resolve()).toMatchObject({ orgId });
			// Old app writers must still trigger revocation when routing is disabled.
			holder.enabled = false;
			await prior
				.update(orgs)
				.set({ customDomain: null, domainStatus: null })
				.where(eq(orgs.id, orgId));
			await prior
				.update(orgs)
				.set({ customDomain: HOST_A, domainStatus: 'active' })
				.where(eq(orgs.id, orgId));
			holder.enabled = true;
			expect(await resolve()).toBeNull();
			if (!exchanged.cookie) throw new Error('Missing upgraded cookie');
			expect(
				await resolveLabelSession(prior, { sessionId: exchanged.cookie, host: HOST_A })
			).toBeNull();
		} finally {
			holder.db = db;
			holder.enabled = true;
		}
	});

	it('lands via the RLS-visible provisioned host only, never the requested replacement', async () => {
		const member = { ...asMember(MEMBER, [orgA]).memberships[0], role: 'viewer' as const };
		const locals: App.Locals = {
			user: { ...labelSessionUser(MEMBER), user_metadata: { last_org_id: orgA } },
			db: scopedTo(db, MEMBER),
			brand: DEFAULT_BRAND,
			membership: member,
			memberships: [member],
			hitRateLimit: vi.fn(async () => 0),
			supabase: createClient('https://auth.example.test', 'test', {
				auth: { persistSession: false, autoRefreshToken: false, detectSessionInUrl: false },
				global: {
					fetch: vi.fn<typeof fetch>().mockRejectedValue(new Error('Unexpected auth request'))
				}
			})
		};
		const cookies: Cookies = {
			parse: vi.fn<Cookies['parse']>(),
			get: vi.fn(),
			getAll: vi.fn(() => []),
			set: vi.fn(),
			delete: vi.fn(),
			serialize: vi.fn(() => '')
		};
		const land = () => landOnLabel(locals, cookies, member);
		await db
			.update(orgs)
			.set({ domainRequested: 'pending.example.test', domainStatus: 'awaiting_dns' })
			.where(eq(orgs.id, orgA));
		try {
			expect(await land()).toBe('/go/' + HOST_A + '?org=' + orgA);
			await db.update(orgs).set({ customDomain: null }).where(eq(orgs.id, orgA));
			expect(await land()).toBeNull();
		} finally {
			await db
				.update(orgs)
				.set({ domainRequested: null, customDomain: HOST_A, domainStatus: 'active' })
				.where(eq(orgs.id, orgA));
		}
	});

	it('gives a member a session for their label, and stores only hashes', async () => {
		const ticket = await ticketFor(HOST_A);
		const stored = await db
			.select()
			.from(labelHandoffs)
			.where(eq(labelHandoffs.ticketHash, sha256(ticket)));
		expect(stored).toHaveLength(1);
		expect(stored[0]).toMatchObject({ userId: MEMBER, orgId: orgA, host: HOST_A });

		const { location, cookie } = await open(HOST_A, ticket);
		expect(location).toBe('/?signed-in');
		expect(cookie).toMatch(/^[A-Za-z0-9_-]{43}$/);
		const resolved = await resolveLabelSession(db, { sessionId: cookie as string, host: HOST_A });
		expect(resolved).toMatchObject({ userId: MEMBER, orgId: orgA, role: 'catalog_manager' });
		const rows = await db
			.select()
			.from(labelSessions)
			.where(eq(labelSessions.idHash, sha256(cookie as string)));
		expect(rows).toHaveLength(1);
	});

	it('is single-use: the same ticket opened twice makes one session', async () => {
		const ticket = await ticketFor(HOST_A);
		const before = await sessions();
		const first = await open(HOST_A, ticket);
		const second = await open(HOST_A, ticket);
		expect(first.location).toBe('/?signed-in');
		expect(second).toEqual({ location: '/login?link=invalid', cookie: undefined });
		expect(await sessions()).toBe(before + 1);
	});

	it('two opens at once still make one session', async () => {
		const ticket = await ticketFor(HOST_A);
		const before = await sessions();
		const results = await Promise.all([open(HOST_A, ticket), open(HOST_A, ticket)]);
		expect(results.map((r) => r.location).sort()).toEqual(['/?signed-in', '/login?link=invalid']);
		expect(await sessions()).toBe(before + 1);
	});

	it('expires after 60 seconds', async () => {
		const ticket = await ticketFor(HOST_A);
		vi.setSystemTime(new Date(T0.getTime() + 61_000));
		const before = await sessions();
		expect(await open(HOST_A, ticket)).toEqual({
			location: '/login?link=invalid',
			cookie: undefined
		});
		expect(await sessions()).toBe(before);
	});

	it('is still good a moment before it expires', async () => {
		const ticket = await ticketFor(HOST_A);
		vi.setSystemTime(new Date(T0.getTime() + 59_000));
		expect((await open(HOST_A, ticket)).location).toBe('/?signed-in');
	});

	it('works on the host it was minted for only, and another host does not use it up', async () => {
		const ticket = await ticketFor(HOST_A);
		const before = await sessions();
		// The person belongs to both labels, and HOST_B is a label's domain: still the wrong host.
		expect(await open(HOST_B, ticket)).toEqual({
			location: '/login?link=invalid',
			cookie: undefined
		});
		expect(await open('labelkit.co', ticket)).toEqual({
			location: '/login?link=invalid',
			cookie: undefined
		});
		expect(await sessions()).toBe(before);
		expect((await open(HOST_A, ticket)).location).toBe('/?signed-in');
	});

	it('is refused for a person who is not a member: no ticket from /go, none that works from the table', async () => {
		const before = await tickets();
		// OTHER belongs to B only; HOST_A is A's. /go says 404 and writes nothing.
		await expect(
			go({
				url: new URL('https://labelkit.co/go/'),
				params: { host: HOST_A },
				locals: asMember(OTHER, [orgB])
			} as never)
		).rejects.toMatchObject({ status: 404 });
		// Even a stale membership in the hook cannot mint a ticket.
		await expect(
			go({
				url: new URL('https://labelkit.co/go/'),
				params: { host: HOST_A },
				locals: asMember(OTHER, [orgA])
			} as never)
		).rejects.toMatchObject({ status: 404 });
		expect(await tickets()).toBe(before);
	});

	it('is refused when the person has left the label since the ticket was minted', async () => {
		const leaver = '00000000-0000-7000-8000-0000000000c3';
		await db.insert(memberships).values({
			orgId: orgA,
			userId: leaver,
			role: 'viewer',
			onboardedAt: new Date('2026-11-26T08:00:00Z')
		});
		const ticket = await ticketFor(HOST_A, leaver, [orgA]);
		await db.delete(memberships).where(eq(memberships.userId, leaver));
		expect(await open(HOST_A, ticket)).toEqual({
			location: '/login?link=invalid',
			cookie: undefined
		});
	});

	it('does not mint for a host that is not the label’s active domain, or for a closed label', async () => {
		await expect(
			go({
				url: new URL('https://labelkit.co/go/'),
				params: { host: 'nobody.example.test' },
				locals: asMember(MEMBER, [orgA, orgB])
			} as never)
		).rejects.toMatchObject({ status: 404 });

		await db
			.update(orgs)
			.set({ closedAt: T0, purgeAfter: new Date(T0.getTime() + 30 * 24 * 3600 * 1000) })
			.where(eq(orgs.id, orgB));
		try {
			await expect(
				go({
					url: new URL('https://labelkit.co/go/'),
					params: { host: HOST_B },
					locals: asMember(MEMBER, [orgA, orgB])
				} as never)
			).rejects.toMatchObject({ status: 404 });
		} finally {
			await db.update(orgs).set({ closedAt: null, purgeAfter: null }).where(eq(orgs.id, orgB));
		}
	});

	it('gives a member of several labels a session for the one whose host they opened', async () => {
		const a = await open(HOST_A, await ticketFor(HOST_A));
		const b = await open(HOST_B, await ticketFor(HOST_B));
		expect(
			await resolveLabelSession(db, { sessionId: a.cookie as string, host: HOST_A })
		).toMatchObject({ orgId: orgA });
		expect(
			await resolveLabelSession(db, { sessionId: b.cookie as string, host: HOST_B })
		).toMatchObject({ orgId: orgB });
		// Neither cookie works on the other label's host.
		expect(
			await resolveLabelSession(db, { sessionId: a.cookie as string, host: HOST_B })
		).toBeNull();
		expect(
			await resolveLabelSession(db, { sessionId: b.cookie as string, host: HOST_A })
		).toBeNull();
	});
});
