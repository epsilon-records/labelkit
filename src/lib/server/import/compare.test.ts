import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { generateErn } from '../ddex/ern';
import { completeErnFixture, testContext } from '../ddex/ern.fixture';
import { compareErn } from './compare';

const xml = generateErn(completeErnFixture(), testContext).xml!;
const dated = xml.replace(
	/<\/(Release|SoundRecording)>/g,
	'<OriginalReleaseDate>2020-02-29</OriginalReleaseDate>$&'
);
const docs = [{ name: 'fixture.xml', text: dated }];
const metadata = {
	title: 'Fixture & <sound>',
	versionTitle: 'Test version',
	artists: ['Fixture & Company'],
	originalReleaseDate: '2020-02-29'
};
const track = { ...metadata, position: 1, isrc: 'zz-tst-26-00001', durationMs: 1001 };
const release = { ...metadata, upc: '0123456789012', tracks: [track] };
const input = { store: 'Fixture', releases: [release] };

it('compares by canonical identifiers and slot, preserving all differences on both levels', () => {
	const change = { title: 'Other', artists: ['Other'], originalReleaseDate: '2020-03-01' };
	const result = compareErn(docs, {
		...input,
		releases: [
			{
				...release,
				...change,
				ernUpc: '123456789012',
				upc: '012345678905',
				tracks: [{ ...track, ...change, isrc: 'ZZTST2600002', durationMs: 1000 }]
			}
		]
	});
	expect(result.releases[0]).toMatchObject({
		status: 'mismatched',
		differences: [
			{ field: 'upc', ern: '123456789012', store: '012345678905' },
			{ field: 'title' },
			{ field: 'artists' },
			{ field: 'originalReleaseDate', ern: '2020-02-29' }
		],
		tracks: [
			{
				status: 'mismatched',
				differences: [
					{ field: 'isrc' },
					{ field: 'title' },
					{ field: 'artists' },
					{ field: 'durationMs', ern: 1001, store: 1000 },
					{ field: 'originalReleaseDate' }
				]
			}
		]
	});
});
it('keeps snapshots and disc slots isolated and never chooses duplicate candidates', () => {
	const run = (releases: unknown[]) => compareErn(docs, { store: 'Second', releases });
	expect(run([release, release]).releases[0].status).toBe('ambiguous');
	const other = { ...release, upc: '012345678905' };
	expect(run([other])).toMatchObject({
		releases: [{ status: 'missing' }],
		extraReleases: [{ upc: other.upc }]
	});
	expect(run([{ ...release, tracks: [track, track] }]).releases[0]).toMatchObject({
		tracks: [{ status: 'ambiguous' }]
	});
	expect(run([{ ...release, tracks: [{ ...track, disc: 2 }] }]).releases[0]).toMatchObject({
		tracks: [{ status: 'missing' }],
		extraTracks: [{ disc: 2 }]
	});
	expect(run([release]).releases[0]).toMatchObject({
		status: 'matched',
		tracks: [{ status: 'matched' }]
	});
});
it('does not substitute ReleaseDate or accept a partial plan', () => {
	expect(compareErn([{ name: 'fixture.xml', text: xml }], input).releases[0]).toMatchObject({
		status: 'incomplete',
		differences: [{ field: 'originalReleaseDate', ern: null, reason: 'missing' }]
	});
	expect(() => compareErn([...docs, { name: 'bad.xml', text: 'broken' }], input)).toThrow(
		'bad.xml'
	);
	expect(() => compareErn(docs, { ...input, tenant: 'unexpected' })).toThrow();
});
it('runs offline with no credentials or filesystem write permission', () => {
	const dir = mkdtempSync(join(tmpdir(), 'ern-'));
	try {
		const source = join(dir, 'fixture.xml'),
			store = join(dir, 'store.json');
		writeFileSync(source, dated);
		writeFileSync(store, JSON.stringify(input));
		const output = execFileSync(
			process.execPath,
			[
				'--permission',
				'--allow-fs-read=*',
				'--allow-worker',
				'--allow-child-process',
				'--import',
				'tsx',
				'src/lib/server/import/compare-cli.ts',
				source,
				store
			],
			{ encoding: 'utf8', env: { TSX_DISABLE_CACHE: '1' } }
		);
		expect(JSON.parse(output)).toMatchObject({
			store: 'Fixture',
			releases: [{ status: 'matched' }]
		});
		expect(readdirSync(dir).sort()).toEqual(['fixture.xml', 'store.json']);
		expect(readFileSync(source, 'utf8')).toBe(dated);
		expect(readFileSync(store, 'utf8')).toBe(JSON.stringify(input));
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});
