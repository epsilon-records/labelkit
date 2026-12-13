import { and, desc, eq, sql } from 'drizzle-orm';
import { z } from 'zod';
import type { Actor, Database } from './audit';
import { proposedChanges, type ProposedChange } from './db/schema';
import { uuidv7 } from './db/uuidv7';

/**
 * Proposed changes to the catalogue (labelkit#281 step 1, knowledge labelkit 0055).
 *
 * A proposal holds the fields it would change with their current and proposed values, who proposed
 * it, and a risk. Step 1 only creates and lists them: nothing decides or applies one, so every row
 * stays `pending`. The database is the authority on who may read and propose (migration 0047); the
 * checks here shape the data and set the risk.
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
	input: ProposalInput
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
