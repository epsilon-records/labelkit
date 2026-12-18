import { randomUUID } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { listApiKeys, resolveApiKey, sha256 } from '#lib/server/api-keys.js';
import { auditLog, memberships, orgs } from '#lib/server/db/schema.js';
import { scopedTo } from '#lib/server/db/scoped.js';
import { createTestDb } from '#lib/server/test-db.js';
import { actions } from './+page.server';

it('requires confirmation for this label and keeps the one-time key out of lists and audit data', async () => {
	const { db } = await createTestDb();
	const orgId = randomUUID();
	const userId = randomUUID();
	await db.insert(orgs).values({ id: orgId, name: 'Grants', slug: orgId });
	await db.insert(memberships).values({ orgId, userId, role: 'owner' });
	const run = scopedTo(db, userId);
	const setHeaders = vi.fn();
	const submit = (fields: Record<string, string>) =>
		actions.create({
			request: new Request('http://localhost/org/api-keys?/create', {
				method: 'POST',
				body: new URLSearchParams({ name: 'Importer', ...fields })
			}),
			locals: { membership: { orgId, role: 'owner' }, db: run },
			setHeaders
		} as unknown as Parameters<typeof actions.create>[0]);
	expect(await submit({ integration: randomUUID() })).toMatchObject({ status: 403 });
	expect(await submit({ scopes: 'catalog:write' })).toMatchObject({ status: 400 });
	expect(setHeaders).not.toHaveBeenCalled();
	const result = (await submit({ integration: orgId })) as { created: { key: string } };
	expect(setHeaders).toHaveBeenCalledWith({ 'cache-control': 'private, no-store' });
	const key = result.created.key;
	expect((await resolveApiKey(db, key))?.scopes).toEqual(['catalog:write']);
	const exposed = JSON.stringify([
		await run((tx) => listApiKeys(tx, orgId)),
		await db.select().from(auditLog)
	]);
	expect(exposed.includes(key)).toBe(false);
	expect(exposed.includes(sha256(key))).toBe(false);
});
