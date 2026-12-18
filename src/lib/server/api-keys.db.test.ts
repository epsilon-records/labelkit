import { and, eq, sql } from 'drizzle-orm';
import { beforeAll, describe, expect, it } from 'vitest';
import { createApiKey, listApiKeys, resolveApiKey, revokeApiKey } from './api-keys';
import { listMembers } from './members';
import { closeOrg, reopenOrg } from './purge';
import { labels, memberships, orgs } from './db/schema';
import { asUser, scopedTo } from './db/scoped';
import { createTestDb } from './test-db';

const ownerA = '00000000-0000-7000-8000-0000000000f1';
const ownerB = '00000000-0000-7000-8000-0000000000f2';
const viewerA = '00000000-0000-7000-8000-0000000000f3';

describe('API keys (database)', () => {
	let db: Awaited<ReturnType<typeof createTestDb>>['db'];
	let orgA: string;
	let orgB: string;

	beforeAll(async () => {
		({ db } = await createTestDb());
		[{ id: orgA }] = await db.insert(orgs).values({ name: 'Keys A', slug: 'keys-a' }).returning();
		[{ id: orgB }] = await db.insert(orgs).values({ name: 'Keys B', slug: 'keys-b' }).returning();
		await db.insert(memberships).values([
			{ orgId: orgA, userId: ownerA, role: 'owner' },
			{ orgId: orgA, userId: viewerA, role: 'viewer' },
			{ orgId: orgB, userId: ownerB, role: 'owner' }
		]);
		await db.insert(labels).values([
			{ orgId: orgA, name: 'Imprint A' },
			{ orgId: orgB, name: 'Imprint B' }
		]);
	});

	it('an owner creates a key that reads its own label only, as an agent', async () => {
		const { key } = await asUser(db, ownerA, (tx) =>
			createApiKey(tx, orgA, { name: 'Site', scopes: ['catalog:read'] })
		);
		const resolved = await resolveApiKey(db, key);
		expect(resolved).toMatchObject({ orgId: orgA, scopes: ['catalog:read'] });
		const seen = await asUser(db, resolved!.actorId, (tx) => tx.select().from(labels));
		expect(seen.map((l) => l.name)).toEqual(['Imprint A']);
		// The key's agent takes no place in the member list.
		const members = await asUser(db, ownerA, (tx) => listMembers(tx, orgA));
		expect(members.map((m) => m.role)).not.toContain('agent');
	});

	it('pins even a multi-label actor and rejects a key whose original agent role changed', async () => {
		const { key } = await asUser(db, ownerA, (tx) =>
			createApiKey(tx, orgA, { name: 'Pinned', scopes: ['catalog:read'] })
		);
		const actorId = (await resolveApiKey(db, key))!.actorId;
		await db.insert(memberships).values({ orgId: orgB, userId: actorId, role: 'catalog_manager' });
		const seen = await scopedTo(db, actorId, { pinOrgId: orgA })((tx) => tx.select().from(labels));
		expect(seen.map((l) => l.name)).toEqual(['Imprint A']);
		await db
			.update(memberships)
			.set({ role: 'catalog_manager' })
			.where(and(eq(memberships.orgId, orgA), eq(memberships.userId, actorId)));
		expect(await resolveApiKey(db, key)).toBeNull();
	});
	it('only owners create keys, and only for their own label', async () => {
		await expect(
			asUser(db, viewerA, (tx) => createApiKey(tx, orgA, { name: 'x', scopes: ['catalog:read'] }))
		).rejects.toMatchObject({ status: 403 });
		await expect(
			asUser(db, ownerA, (tx) => createApiKey(tx, orgB, { name: 'x', scopes: ['catalog:read'] }))
		).rejects.toMatchObject({ status: 403 });
	});

	it('requires explicit owner consent in the issuing label and refuses legacy grants', async () => {
		const input = { name: 'Integration', scopes: ['catalog:write'], trustedIntegration: true };
		for (const caller of [ownerB, viewerA]) {
			await expect(asUser(db, caller, (tx) => createApiKey(tx, orgA, input))).rejects.toMatchObject(
				{ status: 403 }
			);
		}
		await expect(
			asUser(db, ownerA, (tx) => createApiKey(tx, orgA, { ...input, trustedIntegration: false }))
		).rejects.toMatchObject({ status: 400 });
		for (const scope of ['catalog:write', 'integration:create']) {
			await expect(
				asUser(db, ownerA, (tx) =>
					tx.execute(
						sql`select app.create_api_key(gen_random_uuid(), ${orgA}::uuid, 'Old client', 'oldkey01', repeat('0',64), array[${scope}]::text[])`
					)
				)
			).rejects.toThrow();
		}
		const roles = await db.execute(
			sql`select rolname from pg_roles where rolname in ('anon','authenticated','service_role','labelkit_app') and has_function_privilege(rolname,'app.create_api_key(uuid,uuid,text,text,text,text[],boolean)','execute')`
		);
		expect(roles.map((r) => r.rolname)).toEqual(['labelkit_app']);
	});

	it('a revoked key resolves to nothing and its agent loses access', async () => {
		const { id, key } = await asUser(db, ownerA, (tx) =>
			createApiKey(tx, orgA, { name: 'Temp', scopes: ['catalog:read'] })
		);
		const before = await resolveApiKey(db, key);
		await expect(asUser(db, ownerA, (tx) => revokeApiKey(tx, orgB, id))).rejects.toMatchObject({
			status: 403
		});
		expect(await asUser(db, ownerA, (tx) => revokeApiKey(tx, orgA, id))).toBe(true);
		expect(await resolveApiKey(db, key)).toBeNull();
		const seen = await asUser(db, before!.actorId, (tx) => tx.select().from(labels));
		expect(seen).toEqual([]);
		const listed = await asUser(db, ownerA, (tx) => listApiKeys(tx, orgA));
		expect(listed.find((k) => k.id === id)?.revokedAt).not.toBeNull();
	});

	it("a closed label's keys are refused and cannot create; reopening restores them", async () => {
		const [{ id: orgC }] = await db
			.insert(orgs)
			.values({ name: 'Keys C', slug: 'keys-c' })
			.returning();
		await db.insert(memberships).values({ orgId: orgC, userId: ownerA, role: 'owner' });
		const { key } = await asUser(db, ownerA, (tx) =>
			createApiKey(tx, orgC, {
				name: 'Writer',
				trustedIntegration: true,
				scopes: ['catalog:read', 'catalog:write']
			})
		);
		const canCreate = async (actor: string) =>
			asUser(db, actor, async (tx) => {
				const rows = await tx.execute<{ ok: boolean }>(
					sql`select app.can_catalog_create(${orgC}::uuid) as ok`
				);
				return Boolean((rows as unknown as Array<{ ok: boolean }>)[0]?.ok);
			});
		const open = await resolveApiKey(db, key);
		expect(open).not.toBeNull();
		expect(await canCreate(open!.actorId)).toBe(true);

		await asUser(db, ownerA, (tx) => closeOrg(tx, orgC));
		expect(await resolveApiKey(db, key)).toBeNull();
		expect(await canCreate(open!.actorId)).toBe(false);

		await asUser(db, ownerA, (tx) => reopenOrg(tx, orgC));
		expect(await resolveApiKey(db, key)).not.toBeNull();
		expect(await canCreate(open!.actorId)).toBe(true);
	});

	it('the app role cannot read key hashes', async () => {
		await expect(
			asUser(db, ownerA, (tx) => tx.execute(sql`select key_sha256 from api_keys`))
		).rejects.toThrow();
	});
});
