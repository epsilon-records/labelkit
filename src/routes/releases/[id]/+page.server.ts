import { error } from '@sveltejs/kit';
import { getRelease } from '#lib/server/catalog.js';
import { requireScope } from '#lib/server/guard.js';
import { hasScope } from '#lib/server/rbac.js';
import { checkReadiness, loadReadinessInput } from '#lib/server/release-readiness.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ locals, params }) => {
	const m = requireScope(locals, 'catalog:read');
	if (!/^[0-9a-f-]{36}$/.test(params.id)) error(404, 'Release not found');
	const canReadRights = hasScope(m.role, 'rights:read');
	const [release, readinessInput] = await Promise.all([
		locals.db((tx) => getRelease(tx, m.orgId, params.id)),
		locals.db((tx) => loadReadinessInput(tx, m.orgId, params.id, { canReadRights }))
	]);
	if (!release || !readinessInput) error(404, 'Release not found');
	return {
		release,
		readiness: checkReadiness(readinessInput),
		can: { edit: hasScope(m.role, 'catalog:write'), exportErn: m.role === 'owner' }
	};
};
