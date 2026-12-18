import { z } from 'zod';
import { canonicalGtin, normalizeIsrc } from './identifiers';
import { parseErnForComparison, type ErnDocument } from './ern';
import type { PlannedCredit } from './symphonic';

const value = z.string().trim().min(1);
const metadata = {
	title: value.nullable(),
	versionTitle: value.nullable().default(null),
	artists: z.array(value).min(1).nullable(),
	originalReleaseDate: z.iso.date().nullable().default(null)
};
const track = z.strictObject({
	...metadata,
	disc: z.int().positive().default(1),
	position: z.int().positive(),
	isrc: value.transform(normalizeIsrc).nullable(),
	durationMs: z.int().positive().nullable()
});
const release = z
	.strictObject({
		...metadata,
		upc: value.transform((raw) => canonicalGtin(raw) ?? raw).nullable(),
		ernUpc: value
			.refine((raw) => !!canonicalGtin(raw))
			.transform((raw) => canonicalGtin(raw)!)
			.optional(),
		tracks: z.array(track)
	})
	.refine((row) => !!(row.ernUpc || row.upc), 'Supply ernUpc for a missing UPC.');
const snapshot = z.strictObject({ store: value, releases: z.array(release) });

function artists(credits: PlannedCredit[] = []) {
	const names = credits
		.filter((c) => c.role === 'main' || c.role === 'featured')
		.map((c) => c.name);
	return names.length ? names : null;
}

type Fields = Record<string, string | string[] | number | null>;
function compareFields(expected: Fields, actual: Fields) {
	const differences = Object.entries(expected).flatMap(([field, ern]) => {
		const store = actual[field];
		if (field === 'versionTitle' && ern === null && store === null) return [];
		const missing = ern === null || store === null;
		if (!missing && JSON.stringify(ern) === JSON.stringify(store)) return [];
		return [{ field, ern, store, reason: missing ? 'missing' : 'mismatched' }];
	});
	return {
		status: differences.some((d) => d.reason === 'mismatched')
			? 'mismatched'
			: differences.length
				? 'incomplete'
				: 'matched',
		differences
	};
}

// Consume a whole group at once so duplicate candidates can never look like a match.
function group<T>(rows: T[], key: (row: T) => string) {
	const groups = Map.groupBy(rows, key);
	return {
		take(id: string) {
			const candidates = groups.get(id) ?? [];
			groups.delete(id);
			return candidates;
		},
		extras: () => [...groups.values()].flat()
	};
}
const slot = (row: { disc?: number; position: number }) => [row.disc ?? 1, row.position].join(':');

export function compareErn(documents: ErnDocument[], input: unknown) {
	const { store, releases } = snapshot.parse(input);
	const { plan, dates } = parseErnForComparison(documents);
	const byUpc = group(releases, (row) => row.ernUpc ?? row.upc!);
	const results = [...plan.releases.values()].map((row) => {
		const { upc, title, versionTitle } = row;
		const candidates = byUpc.take(upc);
		const releaseFields = {
			upc,
			title,
			versionTitle,
			artists: artists(row.releaseCredits),
			originalReleaseDate: dates.releases.get(upc) ?? null
		};
		const expectedTracks = row.tracks.map(({ disc = 1, position, isrc }) => {
			const recording = plan.recordings.get(isrc)!;
			return {
				disc,
				position,
				isrc,
				title: recording.title,
				versionTitle: recording.versionTitle,
				artists: artists(recording.credits),
				durationMs: recording.durationMs,
				originalReleaseDate: dates.recordings.get(isrc) ?? null
			};
		});
		if (candidates.length !== 1)
			return {
				upc,
				status: candidates.length ? 'ambiguous' : 'missing',
				ern: { ...releaseFields, tracks: expectedTracks },
				candidates
			};
		const actual = candidates[0];
		const bySlot = group(actual.tracks, slot);
		const tracks = expectedTracks.map((ern) => {
			const matches = bySlot.take(slot(ern));
			if (matches.length !== 1)
				return { status: matches.length ? 'ambiguous' : 'missing', ern, candidates: matches };
			return {
				disc: ern.disc,
				position: ern.position,
				isrc: ern.isrc,
				...compareFields(ern, matches[0])
			};
		});
		const { tracks: _, ...fields } = actual;
		return { upc, ...compareFields(releaseFields, fields), tracks, extraTracks: bySlot.extras() };
	});
	return { store, warnings: plan.issues, releases: results, extraReleases: byUpc.extras() };
}
