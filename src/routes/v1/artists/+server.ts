import { createEndpoint } from '#lib/server/api/create.js';
import { listArtistsPage, pageParams, v1 } from '#lib/server/api/v1.js';
import type { RequestHandler } from './$types';

export const POST: RequestHandler = createEndpoint('artist');
export const GET: RequestHandler = v1('catalog:read', ({ url }, { orgId, db }) => {
	const params = pageParams(url);
	return db((tx) => listArtistsPage(tx, orgId, params));
});
