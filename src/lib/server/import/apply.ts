import { createHash } from 'node:crypto';
import { and, eq, inArray } from 'drizzle-orm';
import { type Actor, type AuditRecord, type Database, withAudit } from '../audit';
import {
	credits,
	importRuns,
	labels,
	parties,
	recordings,
	releases,
	releaseTracks
} from '../db/schema';
import { uuidv7 } from '../db/uuidv7';
import { canonicalGtin, gtinForms, partyMatchKey } from './identifiers';
import { type ImportPlan, summarizePlan } from './symphonic';

export type ApplyResult = {
	fingerprint?: string;
	dryRun: boolean;
	importRunId: string | null;
	counts: Record<
		'labels' | 'parties' | 'recordings' | 'releases' | 'tracks' | 'credits',
		{ created: number; updated: number; unchanged: number }
	>;
};

export class StalePreview extends Error {}
export class ImportTrackConflict extends Error {}

class DryRunRollback extends Error {
	constructor(readonly result: ApplyResult) {
		super('dry run');
	}
}

const CHUNK = 500;
async function insertChunked<T>(rows: T[], insert: (chunk: T[]) => Promise<unknown>) {
	for (let i = 0; i < rows.length; i += CHUNK) await insert(rows.slice(i, i + CHUNK));
}

const zero = () => ({ created: 0, updated: 0, unchanged: 0 });

/**
 * Write an import plan to the catalog. Idempotent: re-importing the same file changes nothing.
 * Additive: rows in the catalog that are not in the file are left alone.
 * Batched: a fixed handful of queries per table, whatever the file size, so it fits in a
 * serverless request far from the database.
 * Dry run: everything runs, then the transaction rolls back and only the counts come back.
 */
export async function applyImport(
	db: Database,
	plan: ImportPlan,
	ctx: {
		orgId: string;
		actor: Actor;
		fileName: string;
		fileSha256: string;
		dryRun: boolean;
		source?: 'ddex-ern';
		expectedFingerprint?: string;
	}
): Promise<ApplyResult> {
	if (plan.issues.some((i) => i.level === 'error')) {
		throw new Error('applyImport: the plan has errors; fix the file first');
	}
	const { orgId } = ctx;
	const source = ctx.source ?? 'symphonicms';
	const counts: ApplyResult['counts'] = {
		labels: zero(),
		parties: zero(),
		recordings: zero(),
		releases: zero(),
		tracks: zero(),
		credits: zero()
	};
	const now = new Date();
	// Hash only pre-existing matches in file order. IDs generated during the dry run
	// are rolled back and will be different at confirmation.
	const fingerprint = ctx.source === 'ddex-ern' ? createHash('sha256') : undefined;
	fingerprint?.update(JSON.stringify([orgId, ctx.fileSha256]));

	try {
		return await withAudit(db, { orgId, actor: ctx.actor }, async (tx, audit) => {
			const entries: AuditRecord[] = [];

			// Labels
			const existingLabels = await tx.select().from(labels).where(eq(labels.orgId, orgId));
			const labelId = new Map(existingLabels.map((l) => [l.name, l.id]));
			fingerprint?.update(JSON.stringify(plan.labels.map((name) => labelId.get(name))));
			const newLabels = plan.labels
				.filter((n) => !labelId.has(n))
				.map((name) => ({ id: uuidv7(), orgId, name }));
			if (newLabels.length) await tx.insert(labels).values(newLabels);
			for (const l of newLabels) {
				labelId.set(l.name, l.id);
				entries.push({ entity: 'label', entityId: l.id, action: 'import.create', after: l });
			}
			counts.labels = {
				created: newLabels.length,
				updated: 0,
				unchanged: plan.labels.length - newLabels.length
			};

			// Parties
			const existingParties = await tx.select().from(parties).where(eq(parties.orgId, orgId));
			const partyId = new Map(existingParties.map((p) => [p.matchKey, p.id]));
			fingerprint?.update(JSON.stringify([...plan.parties.keys()].map((key) => partyId.get(key))));
			const newParties = [...plan.parties]
				.filter(([key]) => !partyId.has(key))
				.map(([matchKey, displayName]) => ({ id: uuidv7(), orgId, matchKey, displayName }));
			await insertChunked(newParties, (c) => tx.insert(parties).values(c));
			for (const p of newParties) {
				partyId.set(p.matchKey, p.id);
				entries.push({ entity: 'party', entityId: p.id, action: 'import.create', after: p });
			}
			counts.parties = {
				created: newParties.length,
				updated: 0,
				unchanged: plan.parties.size - newParties.length
			};
			const pid = (name: string) => partyId.get(partyMatchKey(name))!;

			// Recordings
			const isrcs = [...plan.recordings.keys()];
			// Read the version that wins any concurrent edit and keep it locked
			// through fingerprint comparison and commit, including unchanged rows.
			const matches = tx
				.select()
				.from(recordings)
				.where(and(eq(recordings.orgId, orgId), inArray(recordings.isrc, isrcs)));
			const existingRecs = isrcs.length
				? await (ctx.source === 'ddex-ern' ? matches.orderBy(recordings.id).for('update') : matches)
				: [];
			const recByIsrc = new Map(existingRecs.map((r) => [r.isrc, r]));
			const recId = new Map(existingRecs.map((r) => [r.isrc, r.id]));
			const newRecs = [];
			for (const r of plan.recordings.values()) {
				const fields = {
					title: r.title,
					versionTitle: r.versionTitle,
					durationMs: r.durationMs,
					genre: r.genre,
					subgenre: r.subgenre
				};
				const cur = recByIsrc.get(r.isrc);
				fingerprint?.update(JSON.stringify(cur ?? null));
				if (!cur) {
					const row = { id: uuidv7(), orgId, isrc: r.isrc, ...fields };
					newRecs.push(row);
					recId.set(r.isrc, row.id);
					entries.push({
						entity: 'recording',
						entityId: row.id,
						action: 'import.create',
						after: row
					});
					continue;
				}
				// Only fill or correct fields the file has a value for; never blank out data.
				const patch = Object.fromEntries(
					Object.entries(fields).filter(
						([k, v]) => v != null && v !== cur[k as keyof typeof fields]
					)
				);
				if (Object.keys(patch).length) {
					await tx
						.update(recordings)
						.set({ ...patch, updatedAt: now })
						.where(eq(recordings.id, cur.id));
					counts.recordings.updated++;
					entries.push({
						entity: 'recording',
						entityId: cur.id,
						action: 'import.update',
						before: Object.fromEntries(
							Object.keys(patch).map((k) => [k, cur[k as keyof typeof fields]])
						),
						after: patch
					});
				} else {
					counts.recordings.unchanged++;
				}
			}
			await insertChunked(newRecs, (c) => tx.insert(recordings).values(c));
			counts.recordings.created = newRecs.length;

			// Releases
			// A stored UPC/EAN matches the file's however either one is zero-padded.
			const upcs = [
				...new Set([...plan.releases.keys()].flatMap((upc) => [upc, ...gtinForms(upc)]))
			];
			// Locked, as a manual track add locks its release: the track positions read below then
			// hold until this import has written its own.
			const existingRels = upcs.length
				? await tx
						.select()
						.from(releases)
						.where(and(eq(releases.orgId, orgId), inArray(releases.upc, upcs)))
						.for('update')
				: [];
			const relByUpc = new Map(existingRels.map((r) => [r.upc, r]));
			const relByGtin = new Map(existingRels.map((r) => [canonicalGtin(r.upc) ?? r.upc, r]));
			const relId = new Map(existingRels.map((r) => [r.upc, r.id]));
			const newRels = [];
			for (const r of plan.releases.values()) {
				const fields = {
					labelId: labelId.get(r.label)!,
					catalogNumber: r.catalogNumber,
					title: r.title,
					versionTitle: r.versionTitle,
					type: r.type,
					releaseDate: r.releaseDate,
					genre: r.genre,
					subgenre: r.subgenre
				};
				// A padded twin stands in only when the file does not also carry it under its own form.
				const twin = relByGtin.get(canonicalGtin(r.upc) ?? r.upc);
				const cur =
					relByUpc.get(r.upc) ?? (twin && !plan.releases.has(twin.upc) ? twin : undefined);
				if (cur) relId.set(r.upc, cur.id);
				fingerprint?.update(JSON.stringify(cur ?? null));
				if (!cur) {
					const row = { id: uuidv7(), orgId, upc: r.upc, ...fields };
					newRels.push(row);
					relId.set(r.upc, row.id);
					entries.push({
						entity: 'release',
						entityId: row.id,
						action: 'import.create',
						after: row
					});
					continue;
				}
				const patch = Object.fromEntries(
					Object.entries(fields).filter(
						([k, v]) => v != null && v !== cur[k as keyof typeof fields]
					)
				);
				if (Object.keys(patch).length) {
					await tx
						.update(releases)
						.set({ ...patch, updatedAt: now })
						.where(eq(releases.id, cur.id));
					counts.releases.updated++;
					entries.push({
						entity: 'release',
						entityId: cur.id,
						action: 'import.update',
						before: Object.fromEntries(
							Object.keys(patch).map((k) => [k, cur[k as keyof typeof fields]])
						),
						after: patch
					});
				} else {
					counts.releases.unchanged++;
				}
			}
			await insertChunked(newRels, (c) => tx.insert(releases).values(c));
			counts.releases.created = newRels.length;

			// Track lists: replace a release's list only when it differs from the file.
			const releaseIds = [...relId.values()];
			const existingTracks = releaseIds.length
				? await tx.select().from(releaseTracks).where(inArray(releaseTracks.releaseId, releaseIds))
				: [];
			const tracksByRelease = new Map<string, string>();
			const positionByRelease = new Map<string, string>();
			for (const t of existingTracks.sort((a, b) => a.disc - b.disc || a.position - b.position)) {
				const prev = tracksByRelease.get(t.releaseId) ?? '';
				positionByRelease.set([t.releaseId, t.disc, t.position].join(':'), t.recordingId);
				tracksByRelease.set(t.releaseId, `${prev}${t.disc}:${t.position}:${t.recordingId};`);
			}
			const toReplace: string[] = [];
			const trackRows = [];
			for (const r of plan.releases.values()) {
				const id = relId.get(r.upc)!;
				const desired = r.tracks.map((t) => ({
					orgId,
					releaseId: id,
					recordingId: recId.get(t.isrc)!,
					disc: t.disc ?? 1,
					position: t.position
				}));
				if (source === 'ddex-ern') {
					const additions = desired.filter((track) => {
						const position = [id, track.disc, track.position].join(':');
						const existing = positionByRelease.get(position);
						fingerprint?.update(JSON.stringify(existing ?? null));
						if (existing === undefined) return true;
						if (existing !== track.recordingId) {
							throw new ImportTrackConflict(
								'Existing track differs at disc ' +
									track.disc +
									', position ' +
									track.position +
									' for UPC/EAN ' +
									r.upc +
									'.'
							);
						}
						return false;
					});
					counts.tracks.unchanged += desired.length - additions.length;
					counts.tracks.created += additions.length;
					trackRows.push(...additions);
					if (additions.length) {
						entries.push({
							entity: 'release',
							entityId: id,
							action: 'import.tracklist_add',
							after: additions
						});
					}
					continue;
				}
				const sig = desired.map((t) => `${t.disc}:${t.position}:${t.recordingId};`).join('');
				const current = tracksByRelease.get(id);
				if (current === sig) {
					counts.tracks.unchanged += desired.length;
					continue;
				}
				if (current) {
					toReplace.push(id);
					counts.tracks.updated += desired.length;
				} else {
					counts.tracks.created += desired.length;
				}
				trackRows.push(...desired);
				entries.push({
					entity: 'release',
					entityId: id,
					action: current ? 'import.tracklist_replace' : 'import.tracklist_create',
					after: r.tracks
				});
			}
			if (toReplace.length) {
				await tx.delete(releaseTracks).where(inArray(releaseTracks.releaseId, toReplace));
			}
			await insertChunked(trackRows, (c) => tx.insert(releaseTracks).values(c));

			// Credits: add missing ones; existing credits are never removed by an import.
			const existingCredits = await tx.select().from(credits).where(eq(credits.orgId, orgId));
			const creditKeys = new Set(
				existingCredits.map(
					(c) => `${c.recordingId ?? ''}|${c.releaseId ?? ''}|${c.partyId}|${c.role}`
				)
			);
			const newCredits = [];
			const approved = {
				source,
				approvedAt: now,
				approvedBy: `import:${ctx.actor.id}`
			};
			for (const r of plan.recordings.values()) {
				const recordingId = recId.get(r.isrc)!;
				for (const c of r.credits) {
					const partyIdValue = pid(c.name);
					const key = `${recordingId}||${partyIdValue}|${c.role}`;
					fingerprint?.update(creditKeys.has(key) ? '1' : '0');
					if (creditKeys.has(key)) {
						counts.credits.unchanged++;
						continue;
					}
					creditKeys.add(key);
					newCredits.push({
						id: uuidv7(),
						orgId,
						recordingId,
						releaseId: null,
						partyId: partyIdValue,
						role: c.role,
						position: c.position,
						...approved
					});
				}
			}
			for (const r of plan.releases.values()) {
				const releaseId = relId.get(r.upc)!;
				const releaseCredits =
					r.releaseCredits ??
					r.artists.map((name, position) => ({
						name,
						role: 'main' as const,
						position
					}));
				releaseCredits.forEach(({ name, role, position }) => {
					const partyIdValue = pid(name);
					const key = `|${releaseId}|${partyIdValue}|${role}`;
					fingerprint?.update(creditKeys.has(key) ? '1' : '0');
					if (creditKeys.has(key)) {
						counts.credits.unchanged++;
						return;
					}
					creditKeys.add(key);
					newCredits.push({
						id: uuidv7(),
						orgId,
						recordingId: null,
						releaseId,
						partyId: partyIdValue,
						role,
						position,
						...approved
					});
				});
			}
			await insertChunked(newCredits, (c) => tx.insert(credits).values(c));
			counts.credits.created = newCredits.length;
			for (const c of newCredits) {
				entries.push({ entity: 'credit', entityId: c.id, action: 'import.create', after: c });
			}

			// Compare inside the audited transaction. A mismatch rolls back every
			// tentative write, including changes made before a later row lock was acquired.
			const digest = fingerprint?.update(JSON.stringify(counts)).digest('hex');
			if (ctx.expectedFingerprint !== undefined && digest !== ctx.expectedFingerprint)
				throw new StalePreview();

			// The run itself.
			const importRunId = uuidv7();
			const summary = { plan: summarizePlan(plan), counts };
			await tx.insert(importRuns).values({
				id: importRunId,
				orgId,
				source,
				fileName: ctx.fileName,
				fileSha256: ctx.fileSha256,
				actorId: ctx.actor.id,
				summary
			});
			entries.push({
				entity: 'import_run',
				entityId: importRunId,
				action: 'import.run',
				after: summary
			});
			await audit(entries);

			const result: ApplyResult = { dryRun: ctx.dryRun, importRunId, counts, fingerprint: digest };
			if (ctx.dryRun) throw new DryRunRollback({ ...result, importRunId: null });
			return result;
		});
	} catch (e) {
		if (e instanceof DryRunRollback) return e.result;
		// A missing match cannot be row-locked. If another writer inserts it
		// first, the unique constraint aborts this transaction before comparison.
		if (ctx.expectedFingerprint !== undefined) {
			const error = e as { code?: string; cause?: { code?: string } };
			if ((error.code ?? error.cause?.code) === '23505') throw new StalePreview();
		}
		throw e;
	}
}
