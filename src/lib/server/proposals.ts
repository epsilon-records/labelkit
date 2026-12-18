import { and, desc, eq, sql } from 'drizzle-orm';
import { z } from 'zod';
import { EditError, ReleaseForm, updateRelease, type EditCtx } from './catalog-edit';
import { withAudit, type Actor, type Database } from './audit';
import { releases, proposedChanges, type ProposedChange } from './db/schema';
import { uuidv7 } from './db/uuidv7';

/**
 * Proposed changes to the catalogue (EPSILON-500, knowledge labelkit 0055).
 *
 * A proposal holds the fields it would change with their current and proposed values, who proposed
 * it, and a risk. Only explicitly reviewed, versioned release titles can be applied.
 *
 * Risk fails closed. Only the fields below are `low`; every other field, and every entity not listed,
 * is `sensitive`, which always waits for a person. Rights, dates, delivery and money are never
 * listed. A proposal that touches several fields is `low` only if all of them are.
 */
export const LOW_RISK_FIELDS: Readonly<Record<string, readonly string[]>> = {
	release: ['title', 'versionTitle', 'genre', 'subgenre'],
	recording: ['title', 'versionTitle', 'genre', 'subgenre']
};

export type Risk = 'low' | 'sensitive';

export function riskOf(entity: string, fields: readonly string[]): Risk {
	const allowed = Object.hasOwn(LOW_RISK_FIELDS, entity) ? LOW_RISK_FIELDS[entity] : undefined;
	if (!allowed || fields.length === 0) return 'sensitive';
	return fields.every((f) => allowed.includes(f)) ? 'low' : 'sensitive';
}

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
const json: z.ZodType<Json> = z.lazy(() =>
	z.union([
		z.null(),
		z.boolean(),
		z.number().finite(),
		z.string(),
		z.array(json),
		z.record(z.string(), json)
	])
);
const fieldName = z
	.string()
	.min(1)
	.refine((k) => !k.includes('\u0000'), { error: 'A field name cannot contain NUL.' });
const values = z.record(fieldName, json);

export const proposalSchema = z
	.object({
		entity: z.string().trim().min(1),
		entityId: z.string().trim().min(1),
		before: values,
		after: values,
		reason: z.string().trim().max(1000).optional()
	})
	.refine((p) => Object.keys(p.after).length > 0, { error: 'Propose at least one field.' })
	.refine(
		(p) => {
			const b = Object.keys(p.before);
			const a = Object.keys(p.after);
			return a.length === b.length && a.every((k) => Object.hasOwn(p.before, k));
		},
		{ error: 'The before and after must name the same fields.' }
	);

export type ProposalInput = z.input<typeof proposalSchema>;

/** JSON equality that ignores object key order and keeps array order. */
function sameJson(a: unknown, b: unknown): boolean {
	if (a === b) return true;
	if (Array.isArray(a) || Array.isArray(b)) {
		return (
			Array.isArray(a) &&
			Array.isArray(b) &&
			a.length === b.length &&
			a.every((x, i) => sameJson(x, b[i]))
		);
	}
	if (a && b && typeof a === 'object' && typeof b === 'object') {
		const ka = Object.keys(a);
		const kb = Object.keys(b);
		return (
			ka.length === kb.length &&
			ka.every((k) => Object.hasOwn(b, k) && sameJson((a as never)[k], (b as never)[k]))
		);
	}
	return false;
}

/** The fields whose proposed value differs from the current one, with both values. */
export function changedFields(
	before: Record<string, unknown>,
	after: Record<string, unknown>
): { field: string; before: unknown; after: unknown }[] {
	return Object.keys(after)
		.filter((k) => !sameJson(before[k] ?? null, after[k] ?? null))
		.sort()
		.map((field) => ({ field, before: before[field] ?? null, after: after[field] ?? null }));
}

/**
 * Store one pending proposal. Runs on the request's RLS-scoped transaction, so the database refuses a
 * proposal from a viewer, for another label, or as someone else. A proposal that changes nothing is
 * refused here, not stored.
 */
export async function createProposal(
	tx: Database,
	ctx: { orgId: string; actor: Actor },
	input: ProposalInput,
	targetVersion: string | null = null
): Promise<ProposedChange> {
	const p = proposalSchema.parse(input);
	const diff = changedFields(p.before, p.after);
	if (diff.length === 0) throw new Error('The proposal changes nothing.');
	const [row] = await tx
		.insert(proposedChanges)
		.values({
			id: uuidv7(),
			orgId: ctx.orgId,
			entity: p.entity,
			targetVersion,
			entityId: p.entityId,
			before: Object.fromEntries(diff.map((d) => [d.field, d.before])),
			after: Object.fromEntries(diff.map((d) => [d.field, d.after])),
			risk: riskOf(
				p.entity,
				diff.map((d) => d.field)
			),
			proposedBy: ctx.actor.id,
			proposedByKind: ctx.actor.kind,
			reason: p.reason ?? null
		})
		.returning();
	return row;
}

export type ProposalView = {
	supported: boolean;
	id: string;
	entity: string;
	entityId: string;
	status: ProposedChange['status'];
	risk: Risk;
	proposedBy: string;
	proposedByKind: ProposedChange['proposedByKind'];
	reason: string | null;
	createdAt: Date;
	changes: { field: string; before: unknown; after: unknown }[];
};

/** A label's proposals, newest first. RLS limits the rows to the session's label. */
export async function listProposals(
	tx: Database,
	orgId: string,
	status: ProposedChange['status'] = 'pending'
): Promise<ProposalView[]> {
	const rows = await tx
		.select()
		.from(proposedChanges)
		.where(and(eq(proposedChanges.orgId, orgId), eq(proposedChanges.status, status)))
		.orderBy(desc(proposedChanges.createdAt), sql`${proposedChanges.id} DESC`)
		.limit(200);
	return rows.map((r) => ({
		id: r.id,
		supported: supportedTitle(r) !== null,
		entity: r.entity,
		entityId: r.entityId,
		status: r.status,
		risk: r.risk,
		proposedBy: r.proposedBy,
		proposedByKind: r.proposedByKind,
		reason: r.reason,
		createdAt: r.createdAt,
		changes: changedFields(r.before as Record<string, unknown>, r.after as Record<string, unknown>)
	}));
}

const titleInput = ReleaseForm.shape.title.refine((s) => !s.includes('\0'));
const titleChange = z.object({
	entity: z.literal('release'),
	entityId: z.uuid(),
	risk: z.literal('low'),
	targetVersion: z.string().min(1),
	before: z.strictObject({ title: z.string() }),
	after: z.strictObject({ title: titleInput })
});

function supportedTitle(row: ProposedChange) {
	const result = titleChange.safeParse(row);
	if (
		!result.success ||
		result.data.before.title === result.data.after.title ||
		result.data.after.title !== (row.after as { title: string }).title
	)
		return null;
	return result.data;
}

// xmin changes even on a same-millisecond edit or a change followed by a revert.
async function releaseSnapshot(tx: Database, orgId: string, id: string, lock: boolean) {
	const query = tx
		.select({ release: releases, version: sql<string>`xmin::text` })
		.from(releases)
		.where(and(eq(releases.orgId, orgId), eq(releases.id, id)));
	const [row] = await (lock ? query.for('update') : query);
	if (!row) throw new EditError({ form: 'Release unavailable.' });
	return row;
}

export async function proposeReleaseTitle(
	tx: Database,
	ctx: EditCtx,
	id: string,
	fields: Record<string, string>
) {
	const input = z
		.object({
			title: titleInput,
			reason: proposalSchema.shape.reason.refine((s) => !s?.includes('\0'))
		})
		.safeParse(fields);
	if (!z.uuid().safeParse(id).success || !input.success)
		throw new EditError({ form: 'Enter a title and a reason of at most 1,000 characters.' });
	const { release, version } = await releaseSnapshot(tx, ctx.orgId, id, false);
	if (release.updatedAt.toISOString() !== fields.updatedAt)
		throw new EditError({ form: 'Release changed. Reload before proposing.' });
	if (input.data.title === release.title) throw new EditError({ form: 'Enter a different title.' });
	return createProposal(
		tx,
		ctx,
		{
			entity: 'release',
			entityId: id,
			before: { title: release.title },
			after: { title: input.data.title },
			reason: input.data.reason
		},
		version
	);
}

export async function decideProposal(db: Database, ctx: EditCtx, id: string, decision: string) {
	const unavailable = () => new EditError({ form: 'Proposal unavailable or already decided.' });
	if (
		ctx.actor.kind !== 'user' ||
		!z.uuid().safeParse(id).success ||
		(decision !== 'accepted' && decision !== 'rejected')
	)
		throw unavailable();
	return withAudit(db, ctx, async (tx, audit) => {
		const pending = and(
			eq(proposedChanges.id, id),
			eq(proposedChanges.orgId, ctx.orgId),
			eq(proposedChanges.status, 'pending')
		);
		const [row] = await tx.select().from(proposedChanges).where(pending).for('update');
		if (
			!row ||
			(row.proposedByKind === 'agent' &&
				row.proposedBy.toLowerCase() === ctx.actor.id.toLowerCase())
		)
			throw unavailable();
		if (decision === 'accepted') {
			const change = supportedTitle(row);
			if (!change) throw new EditError({ form: 'This change cannot be applied.' });
			const { release: r, version } = await releaseSnapshot(tx, ctx.orgId, change.entityId, true);
			if (version !== change.targetVersion || r.title !== change.before.title)
				throw new EditError({ form: 'Release changed. Reject this proposal and make a new one.' });
			// Use the manual form, but refuse any incidental normalisation of unrelated fields.
			const fields = {
				...r,
				title: change.after.title,
				versionTitle: r.versionTitle ?? '',
				catalogNumber: r.catalogNumber ?? '',
				releaseDate: r.releaseDate ?? '',
				genre: r.genre ?? '',
				subgenre: r.subgenre ?? ''
			};
			const form = ReleaseForm.safeParse(fields);
			if (
				!form.success ||
				Object.entries(form.data).some(([k, v]) => k !== 'title' && r[k as keyof typeof r] !== v)
			)
				throw new EditError({
					form: 'Review the existing release metadata before applying this title.'
				});
			const result = await updateRelease(tx, ctx, r.id, fields, r.updatedAt.toISOString());
			if (!result.changed) throw unavailable();
		}
		const [updated] = await tx
			.update(proposedChanges)
			.set({ status: decision, decidedBy: ctx.actor.id, decidedAt: sql`clock_timestamp()` })
			.where(pending)
			.returning({ id: proposedChanges.id });
		if (!updated) throw unavailable();
		await audit({
			entity: 'proposal',
			entityId: id,
			action: decision,
			before: { status: 'pending' },
			after: {
				status: decision,
				entity: row.entity,
				entityId: row.entityId,
				proposedBy: row.proposedBy,
				proposedByKind: row.proposedByKind,
				before: row.before,
				after: row.after
			}
		});
		return decision;
	});
}
