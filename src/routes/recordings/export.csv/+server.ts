import { error } from '@sveltejs/kit';
import { requireScope } from '#lib/server/guard.js';
import { recordingsCsv } from '#lib/server/recordings-csv.js';
import type { RequestHandler } from './$types';

export const GET: RequestHandler = async ({ locals, url }) => {
	const { orgId } = requireScope(locals, 'catalog:read');
	const requested = url.searchParams.getAll('orgId');
	if (requested.length !== 1 || requested[0] !== orgId) {
		error(409, 'Reload Recordings for the active label before downloading.');
	}
	return new Response(recordingsCsv(locals.db, orgId), {
		headers: {
			'Content-Type': 'text/csv; charset=utf-8',
			'Content-Disposition': 'attachment; filename="recordings.csv"',
			'Cache-Control': 'private, no-store'
		}
	});
};
