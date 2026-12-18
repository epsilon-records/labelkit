import { sql } from 'drizzle-orm';
import { expect, it } from 'vitest';
import { createTestDb } from '#lib/server/test-db.js';
import { auditLog, importRuns, orgs, recordings, releases } from '#lib/server/db/schema.js';
import { generateErn } from '#lib/server/ddex/ern.js';
import { completeErnFixture, testContext } from '#lib/server/ddex/ern.fixture.js';
import { actions } from './+page.server';

async function setup(seed = true) {
	const { db } = await createTestDb();
	const [{ id: orgId }] = await db
		.insert(orgs)
		.values({ name: 'Test label', slug: 'test' })
		.returning();
	const snapshot = completeErnFixture();
	snapshot.release.upc = '012345678905';
	const file = new File([generateErn(snapshot, testContext).xml!], 'fixture.xml');
	const locals = {
		membership: { orgId, orgName: 'Test label', role: 'owner' },
		user: { id: 'u1' },
		db: db.transaction.bind(db)
	};
	async function call(action: 'preview' | 'apply', fields: Record<string, string> = {}) {
		const body = new FormData();
		body.set('format', 'ern');
		body.set('file', file);
		for (const [key, value] of Object.entries(fields)) body.set(key, value);
		const request = new Request('http://localhost/import?/' + action, { method: 'POST', body });
		return actions[action]({ request, locals } as never);
	}
	async function preview() {
		const result = await call('preview');
		expect(result).toMatchObject({ stage: 'previewed' });
		const { sha256, fingerprint } = result as { sha256: string; fingerprint: string };
		return { orgId, sha256, fingerprint };
	}
	const apply = (fields: Record<string, string>) => call('apply', fields);
	if (seed) expect(await apply(await preview())).toMatchObject({ stage: 'imported' });
	return { db, preview, apply };
}

it('refuses a stale ERN without overwriting a manual edit or recording a run', async () => {
	const { db, preview, apply } = await setup();
	const fields = await preview();
	const before = await db.select().from(auditLog);
	await db.update(recordings).set({ title: 'Manual edit' });
	expect(await apply(fields)).toMatchObject({
		status: 409,
		data: { error: expect.stringContaining('Run the dry run again') }
	});
	expect(await db.select().from(recordings)).toMatchObject([{ title: 'Manual edit' }]);
	expect(await db.select().from(importRuns)).toHaveLength(1);
	expect(await db.select().from(auditLog)).toHaveLength(before.length);
	expect(await apply(await preview())).toMatchObject({
		stage: 'imported',
		counts: { recordings: { updated: 1 } }
	});
});

it('accepts an unchanged catalogue and requires a fresh preview even for same-count edits', async () => {
	const { db, preview, apply } = await setup();
	const initial = await preview();
	expect(await apply({ ...initial, fingerprint: '' })).toMatchObject({ status: 409 });
	expect(await apply(initial)).toMatchObject({
		stage: 'imported',
		counts: { recordings: { unchanged: 1 } }
	});
	await db.update(recordings).set({ title: 'First' });
	const fields = await preview();
	await db.update(recordings).set({ title: 'Second' });
	expect(await apply(fields)).toMatchObject({ status: 409 });
	expect(await db.select().from(recordings)).toMatchObject([{ title: 'Second' }]);
});

it.each(['recording', 'release', 'insert'])(
	'waits for a concurrent %s change and rolls back the entire import',
	async (entity) => {
		const { db, preview, apply } = await setup(entity !== 'insert');
		if (entity !== 'insert') await db.update(recordings).set({ title: 'Before import' });
		const fields = await preview();
		let confirmation: ReturnType<typeof apply> | undefined;
		await db.transaction(async (tx) => {
			if (entity === 'insert') {
				await tx
					.insert(recordings)
					.values({ orgId: fields.orgId, isrc: 'ZZTST2600001', title: 'Concurrent edit' });
			} else
				await tx
					.update(entity === 'recording' ? recordings : releases)
					.set({ title: 'Concurrent edit' });
			confirmation = apply(fields);
			await expect
				.poll(
					async () => {
						const [row] = await tx.execute(
							sql`select exists(select from pg_locks where not granted and pg_backend_pid() = any(pg_blocking_pids(pid))) as waiting`
						);
						return row.waiting;
					},
					{ timeout: 3000 }
				)
				.toBe(true);
		});
		expect(await confirmation).toMatchObject({ status: 409 });
		expect(await db.select().from(recordings)).toMatchObject([
			{ title: entity === 'release' ? 'Before import' : 'Concurrent edit' }
		]);
		if (entity === 'release')
			expect(await db.select().from(releases)).toMatchObject([{ title: 'Concurrent edit' }]);
		expect(await db.select().from(importRuns)).toHaveLength(entity === 'insert' ? 0 : 1);
	}
);
