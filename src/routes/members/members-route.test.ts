import { readFileSync } from 'node:fs';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { countSignInHit } from '#lib/server/db/signin-limits.js';
import { memberships, orgInvitations, orgs } from '#lib/server/db/schema.js';
import { asUser, scopedTo } from '#lib/server/db/scoped.js';
import { createTestDb } from '#lib/server/test-db.js';

// A stand-in for Supabase's Auth admin API: records what would have been emailed.
const invite = vi.fn();
vi.mock('#lib/server/auth-admin.js', () => ({
	InviteRefused: class extends Error {},
	authAdmin: () => ({ invite, accounts: async () => new Map() })
}));

const { actions, load } = await import('./+page.server');

const ownerA = '00000000-0000-7000-8000-0000000000a1';
const ownerB = '00000000-0000-7000-8000-0000000000b1';
const newcomer = '00000000-0000-7000-8000-0000000000c1';

function form(fields: Record<string, string>) {
	const body = new FormData();
	for (const [k, v] of Object.entries(fields)) body.set(k, v);
	return new Request('https://erms.epsilonrecords.com/members?/invite', { method: 'POST', body });
}

describe('members page: invite action', () => {
	let db: Awaited<ReturnType<typeof createTestDb>>['db'];
	let orgA: string;
	let orgB: string;

	const hitRateLimit = vi.fn((bucket: string, max: number, seconds: number) =>
		countSignInHit(db, bucket, max, seconds, false)
	);
	const locals = (userId: string, orgId: string, orgName: string) =>
		({
			user: { id: userId },
			membership: { orgId, orgName, role: 'owner' },
			hitRateLimit,
			findInviteAccount: async () => null,
			db: scopedTo(db, userId)
		}) as never;

	beforeEach(async () => {
		invite.mockReset();
		hitRateLimit.mockClear();
		({ db } = await createTestDb());
		[{ id: orgA }] = await db.insert(orgs).values({ name: 'Label A', slug: 'a' }).returning();
		[{ id: orgB }] = await db.insert(orgs).values({ name: 'Label B', slug: 'b' }).returning();
		await db.insert(memberships).values([
			{ orgId: orgA, userId: ownerA, role: 'owner' },
			{ orgId: orgB, userId: ownerB, role: 'owner' }
		]);
	});

	it('requires acknowledgement before removal and still refuses removing the last owner', async () => {
		await db.insert(memberships).values({ orgId: orgA, userId: newcomer, role: 'viewer' });
		const event = (fields: Record<string, string>) =>
			({ request: form(fields), locals: locals(ownerA, orgA, 'Label A') }) as never;
		expect(await actions.remove(event({ userId: newcomer }))).toMatchObject({ status: 400 });
		expect((await db.select().from(memberships)).some((r) => r.userId === newcomer)).toBe(true);
		expect(
			await actions.remove(event({ userId: newcomer, removalConfirmed: 'yes' }))
		).toMatchObject({ ok: true });
		expect((await db.select().from(memberships)).some((r) => r.userId === newcomer)).toBe(false);
		expect(await actions.remove(event({ userId: ownerA, removalConfirmed: 'yes' }))).toMatchObject({
			status: 400
		});
		expect((await db.select().from(memberships)).some((r) => r.userId === ownerA)).toBe(true);
	});

	it('invites into the owner’s own label, naming that label', async () => {
		invite.mockResolvedValue({ userId: newcomer, emailed: true });
		const out = await actions.invite({
			request: form({ email: 'new@example.test', role: 'rights_admin' }),
			locals: locals(ownerA, orgA, 'Label A')
		} as never);
		expect(out).toMatchObject({ ok: true, result: { outcome: 'added' } });
		expect(invite).toHaveBeenCalledWith(
			'new@example.test',
			'Label A',
			orgA,
			ownerA,
			expect.any(Function)
		);
		const rows = await db.select().from(memberships);
		expect(rows.find((r) => r.userId === newcomer)).toMatchObject({
			orgId: orgA,
			role: 'rights_admin'
		});
	});

	it('shares the database allowance across owners racing for hit 20 while another label stays independent', async () => {
		await db.insert(memberships).values({ orgId: orgA, userId: ownerB, role: 'owner' });
		// Spend the first 19 through the RLS-protected invitation trigger. The
		// direct membership path must compete for the same final slot.
		await asUser(db, ownerA, (tx) =>
			tx.insert(orgInvitations).values(
				Array.from({ length: 19 }, () => ({
					orgId: orgA,
					userId: crypto.randomUUID(),
					role: 'viewer' as const,
					invitedBy: ownerA
				}))
			)
		);
		invite.mockResolvedValue({ userId: newcomer, emailed: true });
		const submit = (owner: string, org: string) =>
			actions.invite({
				request: form({
					email: 'new@example.test',
					role: 'viewer',
					invited_by_email: 'forged@example.test',
					orgId: orgB
				}),
				locals: locals(owner, org, 'Label')
			} as never);
		const results = await Promise.all([submit(ownerA, orgA), submit(ownerB, orgA)]);
		expect(results).toEqual(
			expect.arrayContaining([
				expect.objectContaining({ ok: true }),
				expect.objectContaining({
					status: 429,
					data: expect.objectContaining({
						errors: { form: expect.stringContaining('Try again in') }
					})
				})
			])
		);
		expect(invite).toHaveBeenCalledOnce();
		expect(invite.mock.calls[0][3]).toBe(results[0] && 'ok' in results[0] ? ownerA : ownerB);
		await expect(submit(ownerA, orgA)).resolves.toMatchObject({ status: 429 });
		await expect(submit(ownerB, orgB)).resolves.toMatchObject({ ok: true });
		expect(invite).toHaveBeenCalledTimes(2);
	});

	it('keeps the last hit spent after an Auth failure', async () => {
		for (let i = 0; i < 19; i++) await countSignInHit(db, `invite:${orgA}`, 20, 86400, false);
		invite.mockRejectedValueOnce(new Error('Auth unavailable'));
		const submit = () =>
			actions.invite({
				request: form({ email: 'new@example.test', role: 'viewer' }),
				locals: locals(ownerA, orgA, 'Label A')
			} as never);
		await expect(submit()).rejects.toThrow('Auth unavailable');
		await expect(submit()).resolves.toMatchObject({ status: 429 });
		expect(invite).toHaveBeenCalledOnce();
	});

	it('fails closed without disclosing a counter error', async () => {
		hitRateLimit.mockRejectedValueOnce(new Error('private database details'));
		const result = await actions.invite({
			request: form({ email: 'new@example.test', role: 'viewer' }),
			locals: locals(ownerA, orgA, 'Label A')
		} as never);
		expect(result).toMatchObject({ status: 503 });
		expect(JSON.stringify(result)).not.toContain('private database details');
		expect(invite).not.toHaveBeenCalled();
	});

	it('adds a pending account to a second label and grants only verified membership access', async () => {
		await db.insert(memberships).values({ orgId: orgA, userId: newcomer, role: 'viewer' });
		invite.mockResolvedValue({ userId: newcomer, emailed: false });
		const out = await actions.invite({
			request: form({ email: 'pending@example.test', role: 'rights_admin' }),
			locals: locals(ownerB, orgB, 'Label B')
		} as never);
		expect(out).toMatchObject({ ok: true, result: { outcome: 'added' } });
		expect(JSON.stringify(out)).not.toContain('emailed');
		const visible = await asUser(db, newcomer, (tx) => tx.select().from(memberships));
		expect(visible).toEqual(
			expect.arrayContaining([
				expect.objectContaining({ orgId: orgB, userId: newcomer, role: 'rights_admin' }),
				expect.objectContaining({ orgId: orgA, userId: newcomer, role: 'viewer' })
			])
		);
		expect(await asUser(db, ownerA, (tx) => tx.select().from(orgs))).toEqual([
			expect.objectContaining({ id: orgA })
		]);
	});

	it.each([true, false])(
		'returns the same added-member response for emailed=%s',
		async (emailed) => {
			invite.mockResolvedValue({ userId: newcomer, emailed });
			const out = await actions.invite({
				request: form({ email: 'new@example.test', role: 'viewer' }),
				locals: locals(ownerA, orgA, 'Label A')
			} as never);
			expect(out).toEqual({
				action: 'invite',
				ok: true,
				result: { outcome: 'added', email: 'new@example.test' }
			});
		}
	);

	it('does not report missing Auth account lookups as invited', async () => {
		const out = await load({ locals: locals(ownerA, orgA, 'Label A') } as never);
		expect(out).toMatchObject({
			members: [expect.objectContaining({ userId: ownerA, state: 'unknown' })]
		});
	});

	it('uses generic success copy without promising a new email or disclosing an account', () => {
		const page = readFileSync(new URL('./+page.svelte', import.meta.url), 'utf8');
		expect(page).toContain('Member added:');
		expect(page).toContain('Any invitation email will show your confirmed account email address.');
		expect(page).toContain('use their invitation or sign in');
		expect(page).not.toContain('already has an ERMS account');
		expect(page).not.toContain('invited.emailed');
		expect(page).not.toContain('They get an email');
	});

	it('refuses a cross-org invite before any email is sent', async () => {
		// The session claims org B (a forged cookie or a stale membership); the database says no.
		await expect(
			actions.invite({
				request: form({ email: 'new@example.test', role: 'viewer' }),
				locals: locals(ownerA, orgB, 'Label B')
			} as never)
		).rejects.toMatchObject({ status: 403 });
		expect(invite).not.toHaveBeenCalled();
		expect(hitRateLimit).not.toHaveBeenCalled();
		expect((await db.select().from(memberships)).length).toBe(2);
	});

	it('rejects a bad address or role without calling Auth', async () => {
		for (const fields of [
			{ email: 'not-an-address', role: 'viewer' },
			{ email: 'new@example.test', role: 'agent' }
		]) {
			const out = await actions.invite({
				request: form(fields),
				locals: locals(ownerA, orgA, 'Label A')
			} as never);
			expect(out).toMatchObject({ status: 400 });
		}
		expect(invite).not.toHaveBeenCalled();
	});
});
