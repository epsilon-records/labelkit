import { and, asc, eq, inArray, or } from 'drizzle-orm';
import type { Database } from './audit';
import { credits, masters, recordings, releases, releaseTracks, rightsShares } from './db/schema';

/**
 * Release readiness: one answer to "can this release be delivered?".
 *
 * `checkReadiness` is pure. `loadReadinessInput` reads the catalogue through the caller's
 * RLS transaction and hands the facts to it. Each failing line carries a link to where the
 * gap is fixed.
 *
 * The ERN preflight (ddex/ern.ts) is not reused: it needs an export context from the owner,
 * and it also reports facts the schema cannot hold yet, so it never passes today. The
 * metadata check below covers the catalogue fields a person can fix on the release and
 * recording pages, the same ones the preflight reports as missing.
 *
 * The AI-use declaration check (#278) is not here; it waits on that issue's schema.
 */

export type ReadinessInput = {
	release: {
		id: string;
		title: string;
		releaseDate: string | null;
		genre: string | null;
		/** Main-artist credits on the release. */
		artists: { approvedAt: Date | null }[];
	};
	tracks: {
		disc: number;
		position: number;
		recording: {
			id: string;
			title: string;
			durationMs: number | null;
			/** Main-artist credits on the recording. */
			artists: { approvedAt: Date | null }[];
			masterStatuses: string[];
		};
		/**
		 * Territories with master ownership for this recording, or null when the viewer's role
		 * cannot read ownership (row-level security hides it).
		 */
		masterTerritories: string[] | null;
	}[];
};

export type ReadinessProblem = { message: string; href: string };
export type ReadinessCheck = {
	id: 'metadata' | 'rights' | 'masters';
	title: string;
	/** `unknown` when the viewer cannot see the facts the check needs. */
	status: 'pass' | 'fail' | 'unknown';
	summary: string;
	problems: ReadinessProblem[];
};
export type ReadinessReport = { ready: boolean; checks: ReadinessCheck[] };

const trackName = (t: ReadinessInput['tracks'][number]) =>
	`${t.disc > 1 ? `${t.disc}-` : ''}${String(t.position).padStart(2, '0')} ${t.recording.title}`;

function summarise(problems: ReadinessProblem[], passText: string, failNoun: string) {
	return problems.length
		? `${problems.length} ${failNoun}${problems.length === 1 ? '' : 's'} to fix`
		: passText;
}

function metadataCheck(input: ReadinessInput): ReadinessCheck {
	const { release, tracks } = input;
	const edit = `/releases/${release.id}/edit`;
	const problems: ReadinessProblem[] = [];
	if (!release.releaseDate)
		problems.push({ message: 'The release has no release date.', href: edit });
	if (!release.genre?.trim()) problems.push({ message: 'The release has no genre.', href: edit });
	if (!release.artists.some((a) => a.approvedAt))
		problems.push({ message: 'The release has no approved main artist.', href: edit });
	if (!tracks.length)
		problems.push({
			message: 'The release has no tracks.',
			href: `/releases/${release.id}/tracks/new`
		});
	for (const t of tracks) {
		const rec = `/recordings/${t.recording.id}`;
		if (!t.recording.durationMs || t.recording.durationMs <= 0)
			problems.push({ message: `${trackName(t)} has no duration.`, href: `${rec}#details-h` });
		if (!t.recording.artists.some((a) => a.approvedAt))
			problems.push({
				message: `${trackName(t)} has no approved main artist.`,
				href: `${rec}#credits-h`
			});
	}
	return {
		id: 'metadata',
		title: 'Required metadata is complete',
		status: problems.length ? 'fail' : 'pass',
		summary: summarise(problems, 'All required fields are set', 'gap'),
		problems
	};
}

/**
 * LabelKit holds ownership per territory ("WW" or a country). A recording is covered when it has
 * worldwide master ownership: that is the Phase 2 gate (`masterCoverage`), and a release has no
 * territory list of its own. A recording owned only in some countries is listed with those
 * countries, so the gap is visible.
 */
function rightsCheck(input: ReadinessInput): ReadinessCheck {
	const title = 'Rights cover every track and territory';
	if (input.tracks.some((t) => t.masterTerritories === null)) {
		return {
			id: 'rights',
			title,
			status: 'unknown',
			summary: 'Your role cannot see ownership. Ask a rights admin or an owner.',
			problems: []
		};
	}
	const problems: ReadinessProblem[] = [];
	for (const t of input.tracks) {
		const territories = t.masterTerritories ?? [];
		if (territories.includes('WW')) continue;
		problems.push({
			message: territories.length
				? `${trackName(t)} has master ownership only in ${[...territories].sort().join(', ')}, not worldwide.`
				: `${trackName(t)} has no master ownership.`,
			href: `/recordings/${t.recording.id}#master-h`
		});
	}
	return {
		id: 'rights',
		title,
		status: problems.length ? 'fail' : 'pass',
		summary: summarise(problems, 'Every track has worldwide master ownership', 'track'),
		problems
	};
}

/** Reads the master's status until AudioKit's release check (audiokit#109) can be read instead. */
function mastersCheck(input: ReadinessInput): ReadinessCheck {
	const problems: ReadinessProblem[] = [];
	for (const t of input.tracks) {
		const statuses = t.recording.masterStatuses;
		if (statuses.includes('ready')) continue;
		const why = !statuses.length
			? 'has no master file'
			: statuses.includes('verifying')
				? 'has a master that is still being verified'
				: statuses.includes('pending')
					? 'has a master upload that is not finished'
					: 'has no usable master (rejected or aborted)';
		problems.push({
			message: `${trackName(t)} ${why}.`,
			href: `/recordings/${t.recording.id}#master-file-h`
		});
	}
	return {
		id: 'masters',
		title: 'Each track has a ready master',
		status: !input.tracks.length || problems.length ? 'fail' : 'pass',
		summary: !input.tracks.length
			? 'There are no tracks to check'
			: summarise(problems, 'Every track has a ready master', 'track'),
		problems
	};
}

export function checkReadiness(input: ReadinessInput): ReadinessReport {
	const checks = [metadataCheck(input), rightsCheck(input), mastersCheck(input)];
	return { ready: checks.every((c) => c.status === 'pass'), checks };
}

export async function loadReadinessInput(
	db: Database,
	orgId: string,
	releaseId: string,
	opts: { canReadRights: boolean }
): Promise<ReadinessInput | null> {
	const [release] = await db
		.select({
			id: releases.id,
			title: releases.title,
			releaseDate: releases.releaseDate,
			genre: releases.genre
		})
		.from(releases)
		.where(and(eq(releases.orgId, orgId), eq(releases.id, releaseId)));
	if (!release) return null;

	const tracks = await db
		.select({
			disc: releaseTracks.disc,
			position: releaseTracks.position,
			id: recordings.id,
			title: recordings.title,
			durationMs: recordings.durationMs
		})
		.from(releaseTracks)
		.innerJoin(recordings, eq(recordings.id, releaseTracks.recordingId))
		.where(and(eq(releaseTracks.orgId, orgId), eq(releaseTracks.releaseId, releaseId)))
		.orderBy(asc(releaseTracks.disc), asc(releaseTracks.position));
	const recordingIds = [...new Set(tracks.map((t) => t.id))];

	const mainCredits = await db
		.select({
			releaseId: credits.releaseId,
			recordingId: credits.recordingId,
			approvedAt: credits.approvedAt
		})
		.from(credits)
		.where(
			and(
				eq(credits.orgId, orgId),
				eq(credits.role, 'main'),
				recordingIds.length
					? or(eq(credits.releaseId, releaseId), inArray(credits.recordingId, recordingIds))
					: eq(credits.releaseId, releaseId)
			)
		);

	const masterRows = recordingIds.length
		? await db
				.select({ recordingId: masters.recordingId, status: masters.status })
				.from(masters)
				.where(and(eq(masters.orgId, orgId), inArray(masters.recordingId, recordingIds)))
		: [];
	const shareRows =
		opts.canReadRights && recordingIds.length
			? await db
					.select({ recordingId: rightsShares.recordingId, territory: rightsShares.territory })
					.from(rightsShares)
					.where(
						and(
							eq(rightsShares.orgId, orgId),
							eq(rightsShares.right, 'master'),
							inArray(rightsShares.recordingId, recordingIds)
						)
					)
			: [];

	return {
		release: { ...release, artists: mainCredits.filter((c) => c.releaseId === releaseId) },
		tracks: tracks.map((t) => ({
			disc: t.disc,
			position: t.position,
			recording: {
				id: t.id,
				title: t.title,
				durationMs: t.durationMs,
				artists: mainCredits.filter((c) => c.recordingId === t.id),
				masterStatuses: masterRows.filter((m) => m.recordingId === t.id).map((m) => m.status)
			},
			masterTerritories: opts.canReadRights
				? [...new Set(shareRows.filter((s) => s.recordingId === t.id).map((s) => s.territory))]
				: null
		}))
	};
}
