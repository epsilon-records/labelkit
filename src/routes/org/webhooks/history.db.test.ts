import { randomUUID } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { createTestDb } from '#lib/server/test-db.js';
import { orgs, memberships } from '#lib/server/db/schema.js';
import { scopedTo } from '#lib/server/db/scoped.js';
import { changeWebhook } from '#lib/server/api/webhooks.js';
import { actions, load } from './+page.server';

it('queues an explicit signed test for the seen revision only and exposes sanitized owner history', async () => {
	const { db, client } = await createTestDb();
	const [a, b] = await db
		.insert(orgs)
		.values([
			{ name: 'History A', slug: 'history-a' },
			{ name: 'History B', slug: 'history-b' }
		])
		.returning();
	const owner = randomUUID(),
		viewer = randomUUID();
	await db.insert(memberships).values([
		{ userId: owner, role: 'owner', orgId: a.id },
		{ userId: owner, role: 'owner', orgId: b.id },
		{ userId: viewer, role: 'viewer', orgId: a.id }
	]);
	const run = scopedTo(db, owner, { pinOrgId: a.id });
	const created = await run((tx) =>
		changeWebhook(
			tx,
			a.id,
			'create',
			'',
			{ events: ['artist.created'], endpoint: 'https://example.test/' },
			'test:' + Buffer.alloc(32, 2).toString('base64')
		)
	);
	const id = created.subscription.id;
	const [{ revision }] = await client`select revision from outbound.subscriptions where id=${id}`;
	const setHeaders = vi.fn();
	const locals = { membership: { role: 'owner', orgId: a.id, orgName: a.name }, db: run };
	const read = () =>
		load({
			locals,
			setHeaders,
			request: new Request('https://example.test/org/webhooks')
		} as never);
	const submit = (operation: string, seen = revision) =>
		actions.default({
			locals,
			setHeaders,
			request: new Request('https://example.test/org/webhooks', {
				method: 'POST',
				body: new URLSearchParams({
					org: a.id,
					id,
					operation,
					revision: seen,
					endpoint: 'https://wrong.example.test/',
					type: 'artist.deleted'
				})
			})
		} as never);
	expect((await read())?.history).toHaveLength(0);
	expect(await submit('test', randomUUID())).toMatchObject({ status: 409 });
	expect(await submit('test')).toMatchObject({ message: expect.stringContaining('queued') });
	expect(await submit('test')).toMatchObject({ status: 409 });
	const [job] = await client`select body::jsonb as payload,state from outbound.deliveries`;
	expect(job.state).toBe('pending');
	expect(job.payload).toEqual({
		id: expect.any(String),
		type: 'webhook.test',
		occurred_at: expect.any(String)
	});
	const data = await read();
	expect(data?.history).toMatchObject([
		{ event_type: 'webhook.test', attempts: 0, state: 'pending' }
	]);
	expect(JSON.stringify(data)).not.toContain(created.secret);
	expect(JSON.stringify(data)).not.toContain(job.payload.id);
	expect(setHeaders).toHaveBeenCalledWith({ 'cache-control': 'private, no-store' });
	for (const [actor, pin] of [
		[owner, b.id],
		[viewer, a.id]
	]) {
		await client.begin(async (tx) => {
			await tx`set local role labelkit_app`;
			await tx`select set_config('app.pinned_org',${pin},true),set_config('request.jwt.claim.sub',${actor},true)`;
			expect(await tx`select * from outbound.history(${a.id})`).toHaveLength(0);
			expect((await tx`select outbound.queue_test(${a.id},${id},${revision}) as ok`)[0].ok).toBe(
				false
			);
		});
	}
	expect(await submit('disable')).toMatchObject({ message: 'Subscription disabled.' });
	expect(await submit('test')).toMatchObject({ status: 409 });
});
