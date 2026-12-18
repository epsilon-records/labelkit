import { randomUUID } from 'node:crypto';
import { beforeEach, expect, it } from 'vitest';
import { eq, sql } from 'drizzle-orm';
import { createEndpoint } from './create';
import { createApiKey, resolveApiKey, revokeApiKey, generateKey, listApiKeys } from '../api-keys';
import { asUser, scopedTo } from '../db/scoped';
import {
	apiKeys,
	auditLog,
	labels,
	memberships,
	orgs,
	parties,
	recordings,
	releases,
	releaseTracks
} from '../db/schema';
import { createTestDb } from '../test-db';
import { expectMatchesSpec } from './openapi-validate';
let db: Awaited<ReturnType<typeof createTestDb>>['db'];
let orgId: string, labelId: string;
let writer: NonNullable<Awaited<ReturnType<typeof resolveApiKey>>>;
let reader: typeof writer;
const owner = randomUUID();
beforeEach(async () => {
	({ db } = await createTestDb());
	const [org] = await db
		.insert(orgs)
		.values({ name: 'API creation fixture', slug: randomUUID() })
		.returning();
	orgId = org.id;
	await db.insert(memberships).values({ orgId, userId: owner, role: 'owner' });
	const [label] = await db.insert(labels).values({ orgId, name: 'Test imprint' }).returning();
	labelId = label.id;
	for (const scopes of [['catalog:read', 'catalog:write'], ['catalog:read']]) {
		const created = await asUser(db, owner, (tx) =>
			createApiKey(tx, orgId, {
				name: scopes.join(','),
				scopes,
				trustedIntegration: scopes.includes('catalog:write')
			})
		);
		const key = (await resolveApiKey(db, created.key))!;
		if (scopes.includes('catalog:write')) writer = key;
		else reader = key;
	}
});
function call(
	operation: 'release' | 'recording' | 'artist' | 'track',
	body: unknown,
	key = writer,
	id?: string,
	idem?: string
) {
	const path =
		operation === 'track'
			? `/v1/releases/${id}/tracks`
			: `/v1/${operation === 'artist' ? 'artists' : operation + 's'}`;
	const request = new Request('http://localhost' + path, {
		method: 'POST',
		headers: {
			'content-type': 'application/json',
			...(idem !== undefined ? { 'idempotency-key': idem } : {})
		},
		body: JSON.stringify(body)
	});
	return createEndpoint(operation)({
		request,
		url: new URL(request.url),
		params: { id: id ?? '' },
		locals: {
			apiKey: { id: key.id, actorId: key.actorId, scopes: key.scopes },
			membership: { orgId: key.orgId, orgName: 'Test', role: 'agent' },
			db: scopedTo(db, key.actorId, { pinOrgId: key.orgId })
		} as App.Locals
	});
}
const recordingBody = { title: 'New recording', isrc: 'USAAA2600001', duration: '03:00' };
it('declares AI use when a recording is created, and a recording without one reads as not declared', async () => {
	const plain = await (await call('recording', recordingBody)).json();
	expect(plain.recording.ai_use).toBeNull();
	expect(plain.recording.ai_use_parts).toEqual([]);
	const declared = await call('recording', {
		title: 'Declared',
		isrc: 'USAAA2600002',
		ai_use: 'partly',
		ai_use_parts: ['vocals', 'post_production']
	});
	expect(declared.status).toBe(201);
	const body = await declared.json();
	expect(body.recording.ai_use).toBe('partly');
	expect(body.recording.ai_use_parts).toEqual(['vocals', 'post_production']);
	for (const bad of [
		{ ai_use: 'yes' },
		{ ai_use: 'none', ai_use_parts: ['vocals'] },
		{ ai_use: 'partly', ai_use_parts: ['lyrics'] }
	])
		expect((await call('recording', { title: 'Bad', isrc: 'USAAA2600003', ...bad })).status).toBe(
			400
		);
});
it('creates each entity through the shared audited path, including a track on a release', async () => {
	const releaseResponse = await call('release', {
		title: 'New release',
		upc: '000123450102',
		label_id: labelId
	});
	expect(releaseResponse.status).toBe(201);
	const { release } = await releaseResponse.json();
	expect(release.type).toBe('single');
	expect(release.org_id).toBeUndefined();
	expect((await call('recording', recordingBody)).status).toBe(201);
	expect((await call('artist', { display_name: 'Test artist' })).status).toBe(201);
	const [recording] = await db.select().from(recordings);
	expect(
		(
			await call(
				'track',
				{ mode: 'existing', recording_id: recording.id, disc: 1, position: 1 },
				writer,
				release.id
			)
		).status
	).toBe(201);
	expect(
		(
			await call(
				'track',
				{
					mode: 'new',
					title: 'Second track',
					isrc: 'USAAA2600002',
					duration: '32:00',
					disc: 1,
					position: 2
				},
				writer,
				release.id
			)
		).status
	).toBe(201);
	expect(await db.select().from(releaseTracks)).toHaveLength(2);
	const writes = (await db.select().from(auditLog)).filter((a) => a.actorId === writer.actorId);
	expect(writes).toHaveLength(6);
	expect(writes.every((a) => a.actorKind === 'agent')).toBe(true);
});
it('rejects every read-only endpoint and denies direct SQL inserts by a read-only actor', async () => {
	for (const op of ['release', 'recording', 'artist', 'track'] as const)
		expect((await call(op, {}, reader, randomUUID())).status).toBe(403);
	await expect(
		asUser(db, reader.actorId, (tx) =>
			tx.insert(parties).values({ orgId, displayName: 'Denied', matchKey: 'denied' })
		)
	).rejects.toThrow();
	expect(await db.select().from(parties)).toHaveLength(0);
});
it('replays a successful idempotency receipt and rejects changed JSON without duplicate writes', async () => {
	const first = await call('recording', recordingBody, writer, undefined, 'retry-1');
	const again = await call('recording', recordingBody, writer, undefined, 'retry-1');
	expect(first.status).toBe(201);
	expect(again.status).toBe(201);
	expect(await first.json()).toEqual(await again.json());
	expect(
		(await call('recording', { ...recordingBody, title: 'Changed' }, writer, undefined, 'retry-1'))
			.status
	).toBe(409);
	expect(await db.select().from(recordings)).toHaveLength(1);
	expect((await call('artist', { display_name: 'Empty key' }, writer, undefined, '')).status).toBe(
		400
	);
});
it('returns validation and duplicate errors and cannot reference another organisation', async () => {
	expect((await call('release', { title: 'Invalid', upc: 'bad', label_id: labelId })).status).toBe(
		400
	);
	expect((await call('recording', recordingBody)).status).toBe(201);
	expect((await call('recording', recordingBody)).status).toBe(409);
	const [other] = await db.insert(orgs).values({ name: 'Other', slug: randomUUID() }).returning();
	const [label] = await db.insert(labels).values({ orgId: other.id, name: 'Other' }).returning();
	expect(
		(await call('release', { title: 'Cross-org', upc: '000123450102', label_id: label.id })).status
	).toBe(400);
	expect(await db.select().from(releases)).toHaveLength(0);
});
it('revoking the write key closes database write authority too', async () => {
	await db.update(apiKeys).set({ revokedAt: new Date() }).where(eq(apiKeys.id, writer.id));
	expect((await call('artist', { display_name: 'Revoked' })).status).toBe(403);
	const rows = await asUser(db, writer.actorId, (tx) =>
		tx.execute(sql`select app.can_catalog_create(${orgId}::uuid) as allowed`)
	);
	expect((rows as unknown as { allowed: boolean }[])[0].allowed).toBe(false);
});

it('serializes concurrent retries and rolls back failed receipt attempts', async () => {
	const responses = await Promise.all([
		call('artist', { display_name: 'Concurrent' }, writer, undefined, 'parallel'),
		call('artist', { display_name: 'Concurrent' }, writer, undefined, 'parallel')
	]);
	expect(responses.map((r) => r.status)).toEqual([201, 201]);
	expect(await responses[0].json()).toEqual(await responses[1].json());
	expect(await db.select().from(parties)).toHaveLength(1);
	expect(
		(await call('recording', { title: 'Missing ISRC' }, writer, undefined, 'recover')).status
	).toBe(400);
	expect((await call('recording', recordingBody, writer, undefined, 'recover')).status).toBe(201);
});
it('permits derived type refresh but forbids API actors editing unrelated release fields', async () => {
	const response = await call('release', {
		title: 'Original',
		upc: '000123450102',
		label_id: labelId
	});
	const { release } = await response.json();
	await expect(
		asUser(db, writer.actorId, (tx) =>
			tx.update(releases).set({ title: 'Not allowed' }).where(eq(releases.id, release.id))
		)
	).rejects.toThrow();
	expect((await db.select().from(releases))[0].title).toBe('Original');
});
it('sends artists in the documented shape', async () => {
	const response = await call('artist', { display_name: 'Contract artist' });
	expect(response.status).toBe(201);
	const body = await response.json();
	expectMatchesSpec('/v1/artists', '201', body, 'post');
	expect(body.artist).toMatchObject({ display_name: 'Contract artist', kind: 'unknown' });
});
it('keeps one receipt for a track retry that changes the release id letter case', async () => {
	const { release } = await (
		await call('release', { title: 'Case', upc: '000123450102', label_id: labelId })
	).json();
	const track = {
		mode: 'new',
		title: 'Only track',
		isrc: 'USAAA2600003',
		duration: '03:00',
		disc: 1,
		position: 1
	};
	const first = await call('track', track, writer, release.id.toLowerCase(), 'case-retry');
	const again = await call('track', track, writer, release.id.toUpperCase(), 'case-retry');
	expect(first.status).toBe(201);
	expect(again.status).toBe(201);
	expect(await again.json()).toEqual(await first.json());
	expect(await db.select().from(releaseTracks)).toHaveLength(1);
});

it('keeps legacy reads but denies all old writes and receipts, even with cached scopes', async () => {
	const key = generateKey();
	const actorId = randomUUID();
	const id = randomUUID();
	await db.insert(memberships).values({ orgId, userId: actorId, role: 'agent' });
	await db.insert(apiKeys).values({
		orgId,
		actorId,
		id,
		createdBy: owner,
		keySha256: key.hash,
		prefix: key.prefix,
		name: 'Legacy',
		scopes: ['catalog:read', 'catalog:write']
	});
	const resolved = (await resolveApiKey(db, key.key))!;
	expect(resolved.scopes).toEqual(['catalog:read']);
	const listed = await asUser(db, owner, (tx) => listApiKeys(tx, orgId));
	expect(listed.find((k) => k.id === id)).toMatchObject({
		legacyWrite: true,
		scopes: ['catalog:read']
	});
	const stale = { ...writer, id, actorId };
	for (const op of ['artist', 'recording', 'track', 'release'] as const)
		expect(
			(
				await call(
					op,
					op === 'track'
						? { mode: 'existing', recording_id: randomUUID(), disc: 1, position: 1 }
						: {},
					stale,
					randomUUID(),
					'retry'
				)
			).status
		).toBe(403);
	await db.execute(sql`insert into api_create_requests(org_id,actor_id,route,key,fingerprint,response)
 values(${orgId},${actorId},'/v1/artists','retry','old','{}')`);
	expect(
		await asUser(db, actorId, (tx) => tx.execute(sql`select * from api_create_requests`))
	).toHaveLength(0);
	await expect(
		asUser(db, actorId, (tx) =>
			tx.insert(parties).values({ orgId, displayName: 'Denied', matchKey: 'denied' })
		)
	).rejects.toThrow();
	await expect(
		asUser(db, owner, (tx) =>
			tx
				.update(apiKeys)
				.set({ scopes: ['integration:create'] })
				.where(eq(apiKeys.id, id))
		)
	).rejects.toThrow();
});

it('binds grants to the key and actor, including replay after rotation', async () => {
	const body = { display_name: 'Retry' };
	const post = (key: typeof writer) => call('artist', body, key, undefined, 'retry');
	expect((await post(writer)).status).toBe(201);
	expect((await post({ ...writer, id: reader.id })).status).toBe(403);
	const next = await asUser(db, owner, (tx) =>
		createApiKey(tx, orgId, {
			name: 'Replacement',
			scopes: ['catalog:write'],
			trustedIntegration: true
		})
	);
	const rotated = (await resolveApiKey(db, next.key))!;
	expect(rotated.actorId).not.toBe(writer.actorId);
	expect(rotated.scopes).toEqual(['catalog:write']);
	await asUser(db, owner, (tx) => revokeApiKey(tx, orgId, writer.id));
	expect((await post(writer)).status).toBe(403);
	expect(
		(await call('artist', { display_name: 'Replacement' }, rotated, undefined, 'retry')).status
	).toBe(201);
	const entries = await db.select().from(auditLog).where(eq(auditLog.entityId, writer.id));
	expect(entries).toEqual(
		expect.arrayContaining([
			expect.objectContaining({
				actorId: owner,
				action: 'api_key_create',
				after: expect.objectContaining({ scopes: ['catalog:read', 'integration:create'] })
			}),
			expect.objectContaining({ actorId: owner, action: 'api_key_revoke' })
		])
	);
});
