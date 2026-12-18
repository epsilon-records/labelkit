import { json } from '@sveltejs/kit';
import { memberships, orgs } from '#lib/server/db/schema.js';
import { and, eq, isNull, isNotNull, ne, sql } from 'drizzle-orm';
import { z } from 'zod';
import { ApiError, apiErrorResponse } from '#lib/server/api/v1.js';
import { docsRead } from '#lib/server/docs-schema.js';
import { runRead } from '#lib/server/docs-reads.js';
import type { RequestHandler } from './$types';

const headers = { 'Cache-Control': 'private, no-store' };
function session(locals: App.Locals) {
	const m = locals.membership;
	if (!locals.user || locals.apiKey || !m?.onboardedAt || m.closedAt || m.role === 'agent')
		return null;
	return { userId: locals.user.id, orgId: m.orgId, orgName: m.orgName };
}
export const GET: RequestHandler = ({ locals }) => json(session(locals), { headers });

const command = z.strictObject({ userId: z.string(), orgId: z.string(), read: docsRead });

export const POST: RequestHandler = async ({ locals, request, url }) => {
	const active = session(locals);
	if (!active) return new Response(null, { status: 401, headers });
	if (
		request.headers.get('origin') !== url.origin ||
		request.headers.get('content-type') !== 'application/json'
	)
		return new Response(null, { status: 403, headers });
	const parsed = command.safeParse(await request.json().catch(() => null));
	if (!parsed.success) return new Response(null, { status: 400, headers });
	const { userId, orgId, read } = parsed.data;
	if (userId !== active.userId || orgId !== active.orgId)
		return new Response(null, { status: 409, headers });
	try {
		return await locals.db(async (tx) => {
			// Fail closed if the hook lost its pin or membership changed since session verification.
			const [access] = await tx
				.select({ orgId: memberships.orgId })
				.from(memberships)
				.innerJoin(orgs, eq(orgs.id, memberships.orgId))
				.where(
					and(
						eq(memberships.userId, active.userId),
						eq(memberships.orgId, active.orgId),
						sql`app.pinned_org() = ${memberships.orgId}`,
						ne(memberships.role, 'agent'),
						isNotNull(memberships.onboardedAt),
						isNull(orgs.closedAt)
					)
				);
			if (!access) return new Response(null, { status: 403, headers });
			return json(await runRead(tx, active.orgId, read), { headers });
		});
	} catch (error) {
		if (error instanceof ApiError) return apiErrorResponse(error);
		throw error;
	}
};
