import { randomUUID } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { createTestDb } from './test-db';
import { labels, memberships, orgs, parties } from './db/schema';
import { asUser } from './db/scoped';
import { parseKeyRing } from './audiokit-credentials';
import { createRelease, addTrack, createArtist } from './catalog-create';
import { changeWebhook, webhookEvents } from './api/webhooks';
import { runOutboundWorker } from './outbound-worker';

it('captures only committed matching changes and fences retries, rotation and expired work', async () => {
	const { db, client } = await createTestDb();
	const [a, b] = await db
		.insert(orgs)
		.values([
			{ name: 'A', slug: 'out-a' },
			{ name: 'B', slug: 'out-b' }
		])
		.returning();
	const owner = randomUUID();
	await db.insert(memberships).values({ orgId: a.id, userId: owner, role: 'owner' });
	const key = 'test:' + Buffer.alloc(32, 2).toString('base64');
	const input = { endpoint: 'https://hooks.example.test/', events: ['artist.created'] };
	const created = await asUser(db, owner, (tx) =>
		changeWebhook(tx, a.id, 'create', '', input, key)
	);
	const artist = { orgId: a.id, displayName: 'Synthetic', matchKey: 'synthetic' };
	await expect(
		db.transaction(async (tx) => {
			await tx.insert(parties).values(artist);
			throw new Error('rollback');
		})
	).rejects.toThrow('rollback');
	await db.insert(parties).values({ ...artist, orgId: b.id });
	expect(await client`select id from outbound.deliveries`).toHaveLength(0);
	await db.insert(parties).values(artist);
	await client`update parties set display_name='Changed'`;
	const rows = await client`select * from outbound.deliveries`;
	expect(rows).toHaveLength(1);
	expect(rows[0].org_id).toBe(a.id);
	expect(rows[0].body).not.toContain('Synthetic');
	const post = vi.fn().mockResolvedValueOnce(503).mockResolvedValue(204);
	const transport = { post, resolve: async () => ['8.8.8.8'] };
	const worker = await client.reserve();
	try {
		await worker`set role labelkit_outbound_worker`;
		await expect(worker`select * from outbound.subscriptions`).rejects.toThrow();
		const run = () => runOutboundWorker(worker, parseKeyRing(key), transport);
		await run();
		expect(post).toHaveBeenCalledTimes(1);
		expect(
			await client`select state,attempts,status_code,due_at>now() as future from outbound.deliveries`
		).toMatchObject([{ state: 'pending', attempts: 1, status_code: 503, future: true }]);
		await client`update outbound.deliveries set due_at=now()`;
		const [lost] = await worker`select outbound.claim() as job`;
		await run();
		expect(post).toHaveBeenCalledTimes(1);
		await client`update outbound.deliveries set due_at=now()`;
		await run();
		await worker`select outbound.finish(${lost.job.id},${lost.job.lease},500)`;
		expect(await client`select state,attempts,status_code from outbound.deliveries`).toMatchObject([
			{ state: 'sent', attempts: 3, status_code: 204 }
		]);
		await db.insert(parties).values({ ...artist, matchKey: 'second' });
		await asUser(db, owner, (tx) =>
			changeWebhook(tx, a.id, 'rotate', created.subscription.id, null, key)
		);
		await run();
		expect(await client`select id from outbound.deliveries where state='cancelled'`).toHaveLength(
			1
		);
		await db.insert(parties).values({ ...artist, matchKey: 'third' });
		await client`update outbound.deliveries set created_at=now()-interval '25 hours' where state='pending'`;
		await run();
		expect(await client`select id from outbound.deliveries where state='failed'`).toHaveLength(1);
		expect(post).toHaveBeenCalledTimes(2);

		// The attempt budget is independent of the wall-clock deadline. A final
		// redirect must be recorded as failed, even on a newly queued event.
		await db.insert(parties).values({ ...artist, matchKey: 'fourth' });
		await client`update outbound.deliveries set attempts=11 where state='pending'`;
		post.mockResolvedValueOnce(302);
		await run();
		expect(
			await client`select state,status_code from outbound.deliveries where attempts=12`
		).toMatchObject([{ state: 'failed', status_code: 302 }]);
		await run();
		expect(post).toHaveBeenCalledTimes(3);
	} finally {
		await worker`reset role`;
		worker.release();
	}
});

it('fans out exactly the eight approved changes from shared writes and real updates', async () => {
	const { db, client } = await createTestDb();
	const [org] = await db
		.insert(orgs)
		.values({ name: 'Catalogue', slug: 'out-catalogue' })
		.returning();
	const orgId = org.id;
	const owner = randomUUID(),
		ctx = { orgId, actor: { id: owner, kind: 'user' as const } };
	const [label] = await db.insert(labels).values({ orgId, name: 'Test' }).returning();
	await db.insert(memberships).values({ orgId, userId: owner, role: 'owner' });
	await asUser(db, owner, async (tx) => {
		await changeWebhook(
			tx,
			orgId,
			'create',
			'',
			{ events: webhookEvents, endpoint: 'https://example.test/' },
			'test:' + Buffer.alloc(32, 3).toString('base64')
		);
		const release = await createRelease(tx, ctx, {
			title: 'Test release',
			versionTitle: '',
			releaseDate: '',
			catalogNumber: '',
			upc: '000123450102',
			labelId: label.id,
			genre: '',
			subgenre: ''
		});
		await addTrack(tx, ctx, release.id, {
			mode: 'new',
			disc: '1',
			position: '1',
			title: 'Test recording',
			versionTitle: '',
			isrc: 'USAAA2600001',
			duration: '31:00',
			genre: '',
			subgenre: ''
		});
		await createArtist(tx, ctx, { displayName: 'Test artist' });
	});
	await client`update parties set display_name='Changed'`;
	await client`update recordings set title='Changed'`;
	await client`update release_tracks set position=2`;
	await client`update releases set updated_at=now()`;
	await client`delete from release_tracks`;
	const events = await client`select body::jsonb as payload from outbound.deliveries`;
	expect(events.map((r) => r.payload.type).sort()).toEqual([...webhookEvents].sort());
	expect(events.find((r) => r.payload.type === 'track.updated')?.payload).toMatchObject({
		disc: 1,
		position: 2
	});
});
