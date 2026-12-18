import { eq, sql } from 'drizzle-orm';
import { beforeAll, describe, expect, it } from 'vitest';
import { auditLog, memberships, orgs } from './db/schema';
import { asUser } from './db/scoped';
import { provisionFirstLabel, createLabel, labelCreationOpen, labelForm } from './signup';
import { slugFromName } from '../slug';
import { createTestDb } from './test-db';

describe('slugFromName', () => {
	it('suggests a valid address from a label name', () => {
		expect(slugFromName('Épsilon Records')).toBe('epsilon-records');
		expect(slugFromName('  --Nieuwe  Groove!! ')).toBe('nieuwe-groove');
		expect(slugFromName('x'.repeat(60))).toHaveLength(40);
		for (const name of ['Épsilon Records', 'A & B', 'diVerse Records', 'a-'.repeat(30)]) {
			expect(labelForm.shape.slug.safeParse(slugFromName(name)).success).toBe(true);
		}
	});
});

describe('labelForm', () => {
	it('accepts a name and a valid address, and refuses bad ones', () => {
		expect(labelForm.safeParse({ name: ' Label ', slug: 'Label-1' }).data).toEqual({
			name: 'Label',
			slug: 'label-1'
		});
		for (const slug of ['', '-a', 'a-', 'a_b', 'a'.repeat(41), 'é']) {
			expect(labelForm.safeParse({ name: 'L', slug }).success, slug).toBe(false);
		}
		expect(labelForm.safeParse({ name: '  ', slug: 'ok' }).success).toBe(false);
	});
});

it('serialises first-label requests, resumes without switching and isolates accounts', async () => {
	const { db } = await createTestDb();
	await setLabelCreation(db, true);
	const owner = '00000000-0000-7000-8000-00000000c0a1';
	const other = '00000000-0000-7000-8000-00000000c0b0';
	const submit = (slug: string, user = owner) =>
		asUser(db, user, (tx) => provisionFirstLabel(tx, { name: slug, slug }));
	const results = await Promise.all([submit('one'), submit('two')]);
	expect(results.filter((r) => r?.ok)).toHaveLength(1);
	expect(results).toContain(null);
	const [org] = await db.select().from(orgs);
	expect(await submit(org.slug)).toBeNull();
	expect(await submit(org.slug, other)).toEqual({ ok: false, reason: 'slug_taken' });
	expect(
		await asUser(db, other, (tx) => provisionFirstLabel(tx, { name: 'Pinned', slug: 'pinned' }), {
			pinOrgId: org.id
		})
	).toBeNull();
	await db.insert(memberships).values({ orgId: org.id, userId: other, role: 'viewer' });
	expect(await submit('another', other)).toBeNull();
	expect(await db.select().from(orgs)).toHaveLength(1);
	expect(await db.select().from(auditLog).where(eq(auditLog.action, 'create_org'))).toHaveLength(1);
});

describe('self-serve label creation (EPSILON-130)', () => {
	let db: Awaited<ReturnType<typeof createTestDb>>['db'];
	const alice = '00000000-0000-7000-8000-00000000c0a1';
	const bob = '00000000-0000-7000-8000-00000000c0b0';
	const heavy = '00000000-0000-7000-8000-00000000c0f3';

	beforeAll(async () => {
		({ db } = await createTestDb());
		await setLabelCreation(db, true);
	});

	it('creates the org, makes the caller its owner and audits it', async () => {
		const result = await asUser(db, alice, (tx) =>
			createLabel(tx, { name: 'Alice Records', slug: 'alice' })
		);
		expect(result.ok).toBe(true);
		if (!result.ok) return;

		const [org] = await db.select().from(orgs).where(eq(orgs.id, result.orgId));
		expect(org).toMatchObject({ name: 'Alice Records', slug: 'alice' });
		const members = await db.select().from(memberships).where(eq(memberships.orgId, result.orgId));
		expect(members).toEqual([
			expect.objectContaining({ userId: alice, role: 'owner', onboardedAt: null })
		]);
		const audit = await db.select().from(auditLog).where(eq(auditLog.orgId, result.orgId));
		expect(audit).toEqual([
			expect.objectContaining({
				actorId: alice,
				actorKind: 'user',
				entity: 'org',
				action: 'create_org'
			})
		]);
	});

	it('shows the new label to its owner only', async () => {
		const seen = (user: string) =>
			asUser(db, user, (tx) => tx.select({ slug: orgs.slug }).from(orgs));
		expect((await seen(alice)).map((o) => o.slug)).toEqual(['alice']);
		expect(await seen(bob)).toEqual([]);
	});

	it('refuses a taken address without breaking the transaction', async () => {
		const out = await asUser(db, bob, async (tx) => {
			const taken = await createLabel(tx, { name: 'Copycat', slug: 'alice' });
			const after = await createLabel(tx, { name: 'Bob Beats', slug: 'bob' });
			return { taken, after };
		});
		expect(out.taken).toEqual({ ok: false, reason: 'slug_taken' });
		expect(out.after.ok).toBe(true);
	});

	it('refuses an invalid name or address in the database too', async () => {
		for (const input of [
			{ name: ' ', slug: 'blank-name' },
			{ name: 'Bad', slug: 'Bad Slug' }
		]) {
			expect(await asUser(db, bob, (tx) => createLabel(tx, input))).toEqual({
				ok: false,
				reason: 'invalid'
			});
		}
	});

	it('caps an account at three owned labels', async () => {
		for (const n of [1, 2, 3]) {
			const r = await asUser(db, heavy, (tx) =>
				createLabel(tx, { name: `Heavy ${n}`, slug: `heavy-${n}` })
			);
			expect(r.ok).toBe(true);
		}
		expect(
			await asUser(db, heavy, (tx) => createLabel(tx, { name: 'Heavy 4', slug: 'heavy-4' }))
		).toEqual({ ok: false, reason: 'limit' });
	});

	it('serializes competing third labels without blocking another account', async () => {
		const user = crypto.randomUUID();
		const create = (slug: string) =>
			asUser(db, user, (tx) => createLabel(tx, { name: slug, slug }));
		for (const slug of ['cap-one', 'cap-two'])
			expect(await create(slug)).toMatchObject({ ok: true });

		// Hold the winning write uncommitted until PostgreSQL confirms the other
		// request is waiting on this transaction. Distinct slugs avoid a unique-key wait.
		const { competing } = await asUser(db, user, async (tx) => {
			const [winner] = (await tx.execute(sql`select pg_backend_pid() as pid`)) as { pid: number }[];
			expect(await createLabel(tx, { name: 'Third', slug: 'third' })).toMatchObject({ ok: true });
			const competing = Promise.allSettled([create('fourth')]);
			await expect
				.poll(
					async () => {
						const [row] = await db.execute(sql`
							select exists (
								select from pg_locks where locktype = 'advisory' and not granted
								and ${winner.pid}::int = any(pg_blocking_pids(pid))
							) as waiting
						`);
						return row.waiting;
					},
					{ timeout: 3000, interval: 10 }
				)
				.toBe(true);

			await asUser(db, crypto.randomUUID(), async (other) => {
				await other.execute(sql`set local lock_timeout = '1s'`);
				expect(
					await createLabel(other, { name: 'Independent', slug: 'independent' })
				).toMatchObject({ ok: true });
			});
			return { competing };
		});
		expect(await competing).toEqual([
			{ status: 'fulfilled', value: { ok: false, reason: 'limit' } }
		]);
		expect(await db.select().from(memberships).where(eq(memberships.userId, user))).toHaveLength(3);
		expect(await db.select().from(auditLog).where(eq(auditLog.actorId, user))).toHaveLength(3);
		expect(await db.select().from(orgs).where(eq(orgs.slug, 'fourth'))).toHaveLength(0);
	});

	it('refuses a caller with no user id', async () => {
		const err = await db
			.transaction(async (tx) => {
				await tx.execute(sql`select set_config('role', 'labelkit_app', true)`);
				await tx.execute(sql`select app.create_org(gen_random_uuid(), 'Nobody', 'nobody')`);
			})
			.then(
				() => null,
				(e) => e as { cause?: { code?: string } }
			);
		expect(err?.cause?.code).toBe('42501');
	});

	it('keeps app.create_org away from anon and authenticated', async () => {
		for (const role of ['anon', 'authenticated']) {
			const [row] = await db.execute<{ ok: boolean }>(
				sql`select has_function_privilege(${role}, 'app.create_org(uuid, text, text)', 'execute') as ok`
			);
			expect(row.ok, role).toBe(false);
		}
	});
});

describe('label creation switch (labelkit#291)', () => {
	let db: Awaited<ReturnType<typeof createTestDb>>['db'];
	const carol = '00000000-0000-7000-8000-00000000c0c1';

	beforeAll(async () => {
		({ db } = await createTestDb());
	});

	it('starts closed: a signed-in account with no label cannot create one', async () => {
		expect(await asUser(db, carol, labelCreationOpen)).toBe(false);
		expect(
			await asUser(db, carol, (tx) => createLabel(tx, { name: 'Carol Cuts', slug: 'carol' }))
		).toEqual({ ok: false, reason: 'closed' });
		expect(await db.select().from(orgs).where(eq(orgs.slug, 'carol'))).toEqual([]);
		expect(await db.select().from(memberships).where(eq(memberships.userId, carol))).toEqual([]);
	});

	it('opens and closes with a row in the database', async () => {
		await setLabelCreation(db, true);
		expect(await asUser(db, carol, labelCreationOpen)).toBe(true);
		const created = await asUser(db, carol, (tx) =>
			createLabel(tx, { name: 'Carol Cuts', slug: 'carol' })
		);
		expect(created.ok).toBe(true);

		await setLabelCreation(db, false);
		expect(await asUser(db, carol, labelCreationOpen)).toBe(false);
		expect(
			await asUser(db, carol, (tx) => createLabel(tx, { name: 'Carol Two', slug: 'carol-2' }))
		).toEqual({ ok: false, reason: 'closed' });
	});

	it('counts a missing row as closed', async () => {
		await db.execute(sql`delete from app.settings where key = 'label_creation'`);
		expect(await asUser(db, carol, labelCreationOpen)).toBe(false);
		expect(
			await asUser(db, carol, (tx) => createLabel(tx, { name: 'Carol Three', slug: 'carol-3' }))
		).toEqual({ ok: false, reason: 'closed' });
		await db.execute(sql`insert into app.settings (key, enabled) values ('label_creation', false)`);
	});

	it('cannot be changed or read directly by the app role', async () => {
		for (const probe of [
			sql`update app.settings set enabled = true`,
			sql`select enabled from app.settings`
		]) {
			const err = await asUser(db, carol, (tx) => tx.execute(probe)).then(
				() => null,
				(e) => e as { cause?: { code?: string } }
			);
			expect(err?.cause?.code).toBe('42501');
		}
		for (const role of ['anon', 'authenticated']) {
			const [row] = await db.execute<{ ok: boolean }>(
				sql`select has_function_privilege(${role}, 'app.label_creation_open()', 'execute') as ok`
			);
			expect(row.ok, role).toBe(false);
		}
	});
});

async function setLabelCreation(db: Awaited<ReturnType<typeof createTestDb>>['db'], on: boolean) {
	await db.execute(
		sql`update app.settings set enabled = ${on}, updated_at = now() where key = 'label_creation'`
	);
}
