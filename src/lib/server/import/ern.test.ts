import { expect, it } from 'vitest';
import { generateErn } from '../ddex/ern';
import { completeErnFixture, testContext } from '../ddex/ern.fixture';
import { parseErnDocuments } from './ern';
import { MAX_ERN_UPLOAD_BYTES, readErnUpload } from './ern-upload';

function xml() {
	const snapshot = completeErnFixture();
	snapshot.release.upc = '012345678905';
	snapshot.tracks.push({ ...snapshot.tracks[0], disc: 2 });
	const generated = generateErn(snapshot, testContext);
	expect(generated.findings).toEqual([]);
	return generated.xml!;
}

it('reads the exported UPC, ISRC, fractional duration, artists and disc positions', () => {
	const plan = parseErnDocuments([{ name: 'release.xml', text: xml() }]);
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	expect(plan.labels).toEqual(['Fixture label']);
	expect(Array.from(plan.parties.values())).toEqual(['Fixture & Company']);
	expect(plan.recordings.get('ZZTST2600001')).toMatchObject({
		title: 'Fixture & <sound>',
		durationMs: 1001,
		credits: [{ name: 'Fixture & Company', role: 'main', position: 0 }]
	});
	expect(plan.releases.get('012345678905')).toMatchObject({
		genre: 'Test genre',
		releaseCredits: [{ name: 'Fixture & Company', role: 'main', position: 0 }],
		tracks: [
			{ disc: 1, position: 1, isrc: 'ZZTST2600001' },
			{ disc: 2, position: 1, isrc: 'ZZTST2600001' }
		]
	});
});

it('still reads ERN 4.3 files, with the same result as 4.3.2', () => {
	const current = xml();
	const legacy = current.replaceAll('xml/ern/432', 'xml/ern/43');
	expect(legacy).not.toBe(current);
	expect(legacy).toContain('xmlns:ern="http://ddex.net/xml/ern/43"');
	const plan = parseErnDocuments([{ name: 'legacy.xml', text: legacy }]);
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	expect(plan.recordings.get('ZZTST2600001')).toMatchObject({ title: 'Fixture & <sound>' });
	expect(plan.releases.get('012345678905')?.tracks).toHaveLength(2);
	const reference = parseErnDocuments([{ name: 'legacy.xml', text: current }]);
	expect(plan.releases).toEqual(reference.releases);
	expect(plan.recordings).toEqual(reference.recordings);
});

it('reports individual rights, territories, shares and deal paths without importing them', () => {
	const source = xml()
		.replace(
			'</SoundRecording>',
			'<ResourceRightsController><RightSharePercentage>25</RightSharePercentage></ResourceRightsController></SoundRecording>'
		)
		.replace(
			'</ern:NewReleaseMessage>',
			'<DealList><ReleaseDeal><Deal><DealTerms><TerritoryCode>NL</TerritoryCode></DealTerms></Deal></ReleaseDeal></DealList></ern:NewReleaseMessage>'
		);
	const plan = parseErnDocuments([{ name: 'rights.xml', text: source }]);
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	for (const element of [
		'ResourceRightsController',
		'RightSharePercentage',
		'DealTerms',
		'TerritoryCode'
	]) {
		expect(
			plan.issues.some((issue) => issue.message.includes('/' + element + '[1] was not imported.'))
		).toBe(true);
	}
	expect(plan).not.toHaveProperty('rights');
});

it('blocks conflicting catalogue records, broken references and unsupported XML', () => {
	const source = xml();
	const cases = [
		[{ name: 'invalid.xml', text: '<!DOCTYPE ern>' + source }],
		[{ name: 'invalid.xml', text: source.replaceAll('xml/ern/432', 'xml/ern/42') }],
		[
			{
				name: 'invalid.xml',
				text: source.replace(/<ReleaseResourceReference>[^<]+/, '<ReleaseResourceReference>missing')
			}
		],
		[
			{ name: 'one.xml', text: source },
			{ name: 'two.xml', text: source.replaceAll('Fixture &amp; &lt;sound&gt;', 'Other title') }
		]
	];
	for (const docs of cases) {
		expect(parseErnDocuments(docs).issues.some((issue) => issue.level === 'error')).toBe(true);
	}
});

it('reads UTF-8 XML and ZIP entries and rejects invalid or oversized uploads', async () => {
	const zip = Buffer.from(
		'UEsDBBQAAAAIAAAAIQCB58AKCgAAAAgAAAAJAAAAZmlyc3QueG1ss0nLLCou0bcDAFBLAwQUAAAACAAAACEAO4kFBwsAAAAJAAAAEQAAAGZvbGRlci9zZWNvbmQueG1ssylOTc7PS9G3AwBQSwECFAMUAAAACAAAACEAgefACgoAAAAIAAAACQAAAAAAAAAAAAAAgAEAAAAAZmlyc3QueG1sUEsBAhQDFAAAAAgAAAAhADuJBQcLAAAACQAAABEAAAAAAAAAAAAAAIABMQAAAGZvbGRlci9zZWNvbmQueG1sUEsFBgAAAAACAAIAdgAAAGsAAAAAAA==',
		'base64'
	);
	await expect(readErnUpload('releases.zip', zip)).resolves.toEqual([
		{ name: 'first.xml', text: '<first/>' },
		{ name: 'folder/second.xml', text: '<second/>' }
	]);
	await expect(readErnUpload('message.xml', Buffer.from('<first/>'))).resolves.toEqual([
		{ name: 'message.xml', text: '<first/>' }
	]);
	await expect(readErnUpload('bad.zip', Buffer.from('bad'))).rejects.toThrow('could not be read');
	await expect(
		readErnUpload('too-large.xml', Buffer.alloc(MAX_ERN_UPLOAD_BYTES + 1))
	).rejects.toThrow('4 MB');
});

it('uses the current ISRC and ignores proprietary-only IDs', () => {
	const source = xml().replace(
		'<ResourceId>',
		'<ResourceId IsReplaced="1"><ISRC>ZZTST2600002</ISRC></ResourceId><ResourceId><ProprietaryId Namespace="test">p1</ProprietaryId></ResourceId><ResourceId>'
	);
	const plan = parseErnDocuments([{ name: 'replaced.xml', text: source }]);
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	expect([...plan.recordings.keys()]).toEqual(['ZZTST2600001']);
});

it('accepts a trailing XML comment and reports a month-precision date', () => {
	const source =
		xml().replace('2026-11-17</ReleaseDate>', '2026-11</ReleaseDate>') + '<!-- complete -->';
	const plan = parseErnDocuments([{ name: 'complete.xml', text: source }]);
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	expect(plan.releases.get('012345678905')?.releaseDate).toBeNull();
	expect(plan.issues.some((issue) => issue.message.includes('partial precision'))).toBe(true);
});

it('rejects a truncated document before mapping catalogue data', () => {
	const source = xml().replace('</ern:NewReleaseMessage>', '');
	const plan = parseErnDocuments([{ name: 'truncated.xml', text: source }]);
	expect(plan.issues.some((issue) => issue.level === 'error')).toBe(true);
	expect(plan.releases.size).toBe(0);
});

it('reads zero-padded forms of one UPC/EAN as the same release', () => {
	for (const padded of ['012345678905', '0012345678905', '00012345678905']) {
		const source = xml().replace('<ICPN>012345678905<', '<ICPN>' + padded + '<');
		expect(source).toContain(padded);
		const plan = parseErnDocuments([{ name: 'padded.xml', text: source }]);
		expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
		expect([...plan.releases.keys()]).toEqual(['012345678905']);
	}
	// A wrong check digit and a nonzero 14-digit indicator stay refused.
	for (const refused of ['00012345678906', '10012345678902']) {
		const source = xml().replace('<ICPN>012345678905<', '<ICPN>' + refused + '<');
		const plan = parseErnDocuments([{ name: 'refused.xml', text: source }]);
		expect(plan.issues.some((issue) => issue.message.includes('invalid UPC/EAN'))).toBe(true);
	}
});

it('imports the release date marked as the default, wherever it stands', () => {
	const dated = (dates: string) =>
		parseErnDocuments([
			{
				name: 'dates.xml',
				text: xml().replace('<ReleaseDate>2026-11-17</ReleaseDate>', dates)
			}
		]);
	const us = '<ReleaseDate ApplicableTerritoryCode="US">2026-12-01</ReleaseDate>';
	const plan = dated(us + '<ReleaseDate IsDefault="true">2026-11-20</ReleaseDate>');
	expect(plan.issues.filter((issue) => issue.level === 'error')).toEqual([]);
	expect(plan.releases.get('012345678905')?.releaseDate).toBe('2026-11-20');
	expect(plan.issues.some((issue) => issue.message.includes('variants beyond the default'))).toBe(
		true
	);

	// With no default, a date for no single territory comes before a territory's own date.
	expect(
		dated(us + '<ReleaseDate>2026-11-21</ReleaseDate>').releases.get('012345678905')?.releaseDate
	).toBe('2026-11-21');
	expect(
		dated('<ReleaseDate>2026-11-22</ReleaseDate>').releases.get('012345678905')?.releaseDate
	).toBe('2026-11-22');
});
