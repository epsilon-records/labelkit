import { parse } from 'csv-parse/sync';
import { expect, it, vi } from 'vitest';
import { memberships, orgs, recordings } from '#lib/server/db/schema.js';
import { scopedTo } from '#lib/server/db/scoped.js';
import { createTestDb } from '#lib/server/test-db.js';
import { GET } from './+server';

function download(locals: unknown, query = '?orgId=a') {
	return GET({
		locals,
		url: new URL('https://example.test/recordings/export.csv' + query)
	} as never);
}

it.each([
	{ membership: null },
	{ membership: { role: 'agent', orgId: 'a' } },
	{ membership: { role: 'owner', orgId: 'a' }, apiKey: {} }
])('denies non-staff sessions before querying', async (session) => {
	const db = vi.fn();
	await expect(download({ ...session, db })).rejects.toMatchObject({ status: 403 });
	expect(db).not.toHaveBeenCalled();
});

it.each(['', '?orgId=b', '?orgId=a&orgId=b'])(
	'rejects stale or ambiguous label %s',
	async (query) => {
		const db = vi.fn();
		await expect(
			download({ membership: { role: 'owner', orgId: 'a' }, db }, query)
		).rejects.toMatchObject({ status: 409 });
		expect(db).not.toHaveBeenCalled();
	}
);

it.each(['viewer', 'rights_admin', 'catalog_manager', 'owner'])(
	'downloads a header even for an empty label as %s',
	async (role) => {
		const db = vi.fn().mockResolvedValue([]);
		const response = await download({ membership: { role, orgId: 'a' }, db });
		expect(response.headers.get('content-type')).toBe('text/csv; charset=utf-8');
		expect(response.headers.get('content-disposition')).toBe(
			'attachment; filename="recordings.csv"'
		);
		expect(response.headers.get('cache-control')).toContain('no-store');
		expect(await response.text()).toBe(
			'id,isrc,title,version_title,duration_ms,genre,subgenre,ai_use,ai_use_parts\r\n'
		);
	}
);

it('round trips Unicode, quotes and line breaks and protects spreadsheet cells', async () => {
	const title = 'Été, "音"\r\nsecond line';
	const db = vi.fn().mockResolvedValue([
		{
			id: '1',
			isrc: 'AA0000000001',
			title,
			version_title: ' =1',
			duration_ms: 1200,
			genre: '+1',
			subgenre: '@x',
			ai_use: 'partly',
			ai_use_parts: ['vocals', 'post_production']
		}
	]);
	const response = await download({ membership: { role: 'viewer', orgId: 'a' }, db });
	expect(parse(await response.text(), { columns: true })).toEqual([
		{
			id: '1',
			isrc: 'AA0000000001',
			title,
			version_title: "' =1",
			duration_ms: '1200',
			genre: "'+1",
			subgenre: "'@x",
			ai_use: 'partly',
			ai_use_parts: 'vocals|post_production'
		}
	]);
});

it('pages through only the active label even for a member of both labels', async () => {
	const { db } = await createTestDb();
	const userId = crypto.randomUUID();
	const [a, b] = await db
		.insert(orgs)
		.values([
			{ name: 'CSV A', slug: 'csv-a' },
			{ name: 'CSV B', slug: 'csv-b' }
		])
		.returning();
	await db
		.insert(memberships)
		.values([a, b].map(({ id }) => ({ orgId: id, userId, role: 'viewer' as const })));
	await db.insert(recordings).values(
		Array.from({ length: 502 }, (_, i) => ({
			orgId: i === 501 ? b.id : a.id,
			isrc: 'AA000' + String(i).padStart(7, '0'),
			title: String(i),
			versionTitle: i === 500 ? '\t-1+2' : null,
			aiUse: [null, 'none', 'partly', 'all'][i % 4],
			aiUseParts: i % 4 === 2 ? ['instruments'] : []
		}))
	);
	const response = await download(
		{ membership: { role: 'viewer', orgId: a.id }, db: scopedTo(db, userId) },
		'?orgId=' + a.id
	);
	const rows: { title: string; version_title: string; ai_use: string; ai_use_parts: string }[] =
		parse(await response.text(), { columns: true });
	expect(rows).toHaveLength(501);
	expect(rows.find((row) => row.title === '500')?.version_title).toBe("'\t-1+2");
	expect(rows.map((r) => Number(r.title)).sort((x, y) => x - y)).toEqual(
		Array.from({ length: 501 }, (_, i) => i)
	);
	for (const row of rows) {
		const index = Number(row.title) % 4;
		expect(row.ai_use).toBe(['', 'none', 'partly', 'all'][index]);
		expect(row.ai_use_parts).toBe(index === 2 ? 'instruments' : '');
	}
});
