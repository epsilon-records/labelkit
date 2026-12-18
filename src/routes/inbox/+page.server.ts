import { requireScope } from '#lib/server/guard.js';
import { listProposals } from '#lib/server/proposals.js';
import type { PageServerLoad } from './$types';

/**
 * The approval inbox, read-only (labelkit#281 step 1): pending proposed changes for the active label,
 * each with its before and after. Accepting and rejecting come in step 2. Runs through locals.db under
 * RLS, so a label sees its own proposals only.
 */
export const load: PageServerLoad = async ({ locals }) => {
	const m = requireScope(locals, 'catalog:read');
	const proposals = await locals.db((tx) => listProposals(tx, m.orgId));
	return { orgName: m.orgName, proposals };
};
