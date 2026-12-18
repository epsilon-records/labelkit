import { webhookAad } from '../outbound-endpoint';
import { sql } from 'drizzle-orm';
import { expect, it } from 'vitest';
import { createTestDb } from '../test-db';
import { asUser } from '../db/scoped';
import { orgs, memberships } from '../db/schema';
import { createApiKey, resolveApiKey, revokeApiKey } from '../api-keys';
import { changeWebhook } from './webhooks';
import { openWithAad, parseKeyRing } from '../audiokit-credentials';
import { expectMatchesSpec } from './openapi-validate';

it('isolates subscriptions by label and credential, seals and rotates secrets and respects revocation', async () => {
	const { db } = await createTestDb();
	const [a, b] = await db
		.insert(orgs)
		.values([
			{ name: 'Hooks A', slug: 'hooks-a' },
			{ name: 'Hooks B', slug: 'hooks-b' }
		])
		.returning();
	const owner = crypto.randomUUID();
	await db
		.insert(memberships)
		.values([a, b].map(({ id }) => ({ orgId: id, userId: owner, role: 'owner' as const })));
	async function issue(org: string) {
		const key = await asUser(db, owner, (tx) =>
			createApiKey(tx, org, { name: 'Hooks', scopes: ['webhooks:manage'] })
		);
		const resolved = await resolveApiKey(db, key.key);
		expect(resolved?.scopes).toEqual(['webhooks:manage']);
		return resolved!;
	}
	const first = await issue(a.id);
	const ring = 'test:' + Buffer.alloc(32, 1).toString('base64');
	const input = { endpoint: 'https://hooks.example.test/', events: ['artist.created'] };
	const change = (
		actor: string,
		op: Parameters<typeof changeWebhook>[2],
		id = '',
		body: unknown = input
	) => asUser(db, actor, (tx) => changeWebhook(tx, a.id, op, id, body, ring));
	const created = await change(first.actorId, 'create');
	expectMatchesSpec('/v1/webhooks', '201', created, 'post');
	const id = created.subscription.id;
	for (const other of [await issue(a.id), await issue(b.id)])
		await expect(change(other.actorId, 'rotate', id)).rejects.toMatchObject({ status: 404 });
	await expect(
		asUser(db, owner, (tx) => tx.execute(sql`select id from outbound.subscriptions`), {
			pinOrgId: b.id
		})
	).resolves.toHaveLength(0);
	await expect(
		asUser(db, owner, (tx) => tx.execute(sql`select sealed_secret from outbound.subscriptions`))
	).rejects.toThrow();
	await expect(
		change(first.actorId, 'update', id, { ...input, events: ['track.deleted'] })
	).rejects.toMatchObject({ status: 400 });
	expect(await change(first.actorId, 'update', id)).not.toHaveProperty('secret');
	const rotated = await change(first.actorId, 'rotate', id);
	expect(rotated.secret).not.toEqual(created.secret);
	const [row] = await db.execute(sql`select sealed_secret from outbound.subscriptions`);
	expect(openWithAad(parseKeyRing(ring), String(row.sealed_secret), webhookAad(a.id, id))).toBe(
		rotated.secret
	);
	await asUser(db, owner, (tx) => revokeApiKey(tx, a.id, first.id));
	await expect(change(first.actorId, 'rotate', id)).rejects.toMatchObject({ status: 404 });
	const rows = await db.execute(sql`select enabled from outbound.subscriptions where id=${id}`);
	expect(rows[0].enabled).toBe(false);
	const second = await change(owner, 'create');
	expect((await change(owner, 'disable', second.subscription.id)).subscription.enabled).toBe(false);
	await expect(change(owner, 'rotate', id)).rejects.toMatchObject({ status: 404 });
});
