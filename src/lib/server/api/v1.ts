import { json } from '@sveltejs/kit';
import { and, asc, eq, gt } from 'drizzle-orm';
import type { Analysis } from '#lib/analysis.js';
import { recordingAnalysis } from '#lib/server/analysis.js';
import type { Database } from '#lib/server/audit.js';
import { getRecording, getRelease } from '#lib/server/catalog.js';
import { MAX_QUERY, searchCatalog } from '#lib/server/search.js';
import { parties, labels, recordings, releases } from '#lib/server/db/schema.js';
import type { ApiKeyScope } from '#lib/server/api-keys.js';

/**
 * Shared pieces of the public /v1 API (EPSILON-137). The request hook authenticates the key and
 * sets locals.db to the key's agent, under RLS; these helpers check scopes, shape errors the way
 * AudioKit does ({"error": {"code", "message"}}) and page through lists by id cursor (ids are
 * UUIDv7, so id order is creation order).
 */

export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		message: string
	) {
		super(message);
	}
}

export function apiErrorResponse(e: ApiError): Response {
	return json(
		{ error: { code: e.code, message: e.message } },
		{ status: e.status, headers: { 'Cache-Control': 'no-store' } }
	);
}

/** Wrap a /v1 handler: ApiErrors become the error envelope, and every answer is no-store. */
export function v1<E extends { locals: App.Locals }>(
	scope: ApiKeyScope,
	handler: (event: E, ctx: { orgId: string; db: App.Locals['db'] }) => Promise<unknown>,
	status = 200
) {
	return async (event: E): Promise<Response> => {
		try {
			const key = event.locals.apiKey;
			const m = event.locals.membership;
			if (!key || m?.role !== 'agent')
				throw new ApiError(401, 'unauthorized', 'Missing or invalid API key.');
			if (!key.scopes.includes(scope)) {
				throw new ApiError(403, 'insufficient_scope', `This key lacks the ${scope} scope.`);
			}
			const body = await handler(event, { orgId: m.orgId, db: event.locals.db });
			return json(body, { status, headers: { 'Cache-Control': 'no-store' } });
		} catch (e) {
			if (e instanceof ApiError) return apiErrorResponse(e);
			throw e;
		}
	};
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function pageParams(url: URL): { limit: number; after: string | null } {
	const raw = url.searchParams.get('limit');
	const limit = raw === null ? 50 : Number(raw);
	if (!Number.isInteger(limit) || limit < 1 || limit > 200) {
		throw new ApiError(400, 'invalid_request', 'limit must be an integer from 1 to 200.');
	}
	const after = url.searchParams.get('after');
	if (after !== null && !UUID.test(after)) {
		throw new ApiError(400, 'invalid_request', 'after must be an id from a previous page.');
	}
	return { limit, after };
}

export function requireId(id: string, what: string): string {
	if (!UUID.test(id)) throw new ApiError(404, 'not_found', `${what} not found.`);
	return id;
}

function page<T extends { id: string }>(rows: T[], limit: number) {
	const more = rows.length > limit;
	const data = more ? rows.slice(0, limit) : rows;
	return { data, next_cursor: more ? data[data.length - 1].id : null };
}

export async function listReleasesPage(
	tx: Database,
	orgId: string,
	{ limit, after }: { limit: number; after: string | null }
) {
	const rows = await tx
		.select({
			id: releases.id,
			title: releases.title,
			version_title: releases.versionTitle,
			type: releases.type,
			release_date: releases.releaseDate,
			upc: releases.upc,
			catalog_number: releases.catalogNumber,
			label: labels.name,
			updated_at: releases.updatedAt
		})
		.from(releases)
		.innerJoin(labels, eq(labels.id, releases.labelId))
		.where(and(eq(releases.orgId, orgId), after ? gt(releases.id, after) : undefined))
		.orderBy(asc(releases.id))
		.limit(limit + 1);
	return page(rows, limit);
}

export async function listRecordingsPage(
	tx: Database,
	orgId: string,
	{ limit, after }: { limit: number; after: string | null }
) {
	const rows = await tx
		.select({
			id: recordings.id,
			isrc: recordings.isrc,
			title: recordings.title,
			version_title: recordings.versionTitle,
			duration_ms: recordings.durationMs,
			genre: recordings.genre,
			ai_use: recordings.aiUse,
			ai_use_parts: recordings.aiUseParts,
			updated_at: recordings.updatedAt
		})
		.from(recordings)
		.where(and(eq(recordings.orgId, orgId), after ? gt(recordings.id, after) : undefined))
		.orderBy(asc(recordings.id))
		.limit(limit + 1);
	return page(rows, limit);
}

/** An artist as the API sends it: the public columns of a `parties` row, without its internal match key. */
export async function listArtistsPage(
	tx: Database,
	orgId: string,
	{ limit, after }: ReturnType<typeof pageParams>
) {
	const rows = await tx
		.select()
		.from(parties)
		.where(and(eq(parties.orgId, orgId), after ? gt(parties.id, after) : undefined))
		.orderBy(asc(parties.id))
		.limit(limit + 1);
	return {
		data: rows.slice(0, limit).map(artistToWire),
		next_cursor: rows.length > limit ? rows[limit - 1].id : null
	};
}

export function artistToWire(row: {
	id: string;
	displayName: string;
	kind: string;
	createdAt: Date;
}) {
	return {
		id: row.id,
		display_name: row.displayName,
		kind: row.kind,
		created_at: row.createdAt.toISOString()
	};
}

/** camelCase keys to snake_case, recursively, dropping org ids (always the key's own label). */
export function toWire(value: unknown): unknown {
	if (Array.isArray(value)) return value.map(toWire);
	if (value instanceof Date) return value.toISOString();
	if (value && typeof value === 'object') {
		return Object.fromEntries(
			Object.entries(value)
				.filter(([k]) => k !== 'orgId')
				.map(([k, v]) => [k.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`), toWire(v)])
		);
	}
	return value;
}

export async function releaseDetail(tx: Database, orgId: string, id: string) {
	const found = await getRelease(tx, orgId, id);
	if (!found) throw new ApiError(404, 'not_found', 'Release not found.');
	return { release: toWire(found) };
}

export async function recordingDetail(tx: Database, orgId: string, id: string) {
	const found = await getRecording(tx, orgId, id);
	if (!found) throw new ApiError(404, 'not_found', 'Recording not found.');
	return { recording: toWire(found) };
}

/**
 * The `q` of GET /v1/search: 1 to 120 characters once whitespace is collapsed, no control
 * characters. The app's search page cuts a longer query; the API says so instead, so a client
 * never searches for something other than what it sent.
 */
export function searchQuery(url: URL): string {
	const raw = url.searchParams.get('q') ?? '';
	// Checked on the raw value: collapsing whitespace first would turn a tab or newline into a space.
	// eslint-disable-next-line no-control-regex -- NUL and friends are refused by Postgres text
	if (/[\u0000-\u001f\u007f]/.test(raw)) {
		throw new ApiError(400, 'invalid_request', 'q must not contain control characters.');
	}
	const q = raw.replace(/\s+/g, ' ').trim();
	if (!q) throw new ApiError(400, 'invalid_request', 'q is required.');
	if (q.length > MAX_QUERY) {
		throw new ApiError(400, 'invalid_request', `q must be at most ${MAX_QUERY} characters.`);
	}
	return q;
}

/** GET /v1/search: at most 25 releases, 25 recordings and 25 artists. Not paged. */
export async function searchResponse(tx: Database, orgId: string, q: string) {
	return toWire(await searchCatalog(tx, orgId, q));
}

const iso = (d: Date | string | null) => (d === null ? null : new Date(d).toISOString());

/** The seven analysis cards in the API's wire shape. `result` is the stored AudioKit result, as is. */
export function analysisWire(analysis: Analysis) {
	return Object.fromEntries(
		Object.entries(analysis).map(([key, c]) => [
			key,
			{
				key: c.key,
				label: c.label,
				status: c.status,
				reason: c.reason,
				job_id: c.jobId,
				result_job_id: c.resultJobId,
				requested_at: iso(c.requestedAt),
				finished_at: iso(c.finishedAt),
				result: c.result
			}
		])
	);
}

/** GET /v1/recordings/:id/analysis: stored results only; nothing is run. 404 if the recording isn't the label's. */
export async function analysisDetail(tx: Database, orgId: string, id: string) {
	const [found] = await tx
		.select({ id: recordings.id })
		.from(recordings)
		.where(and(eq(recordings.orgId, orgId), eq(recordings.id, id)))
		.limit(1);
	if (!found) throw new ApiError(404, 'not_found', 'Recording not found.');
	return { analysis: analysisWire(await recordingAnalysis(tx, orgId, id)) };
}
