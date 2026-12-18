import { error } from '@sveltejs/kit';
import { requireScope } from '#lib/server/guard.js';
import { hasScope } from '#lib/server/rbac.js';
import { editAction, formFields } from '#lib/server/form.js';
import { listProposals, decideProposal } from '#lib/server/proposals.js';
import type { Actions, PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ locals }) => {
	const m = requireScope(locals, 'catalog:read');
	const proposals = await locals.db((tx) => listProposals(tx, m.orgId));
	return {
		orgName: m.orgName,
		proposals,
		canDecide:
			!!locals.user &&
			!locals.apiKey &&
			hasScope(m.role, 'metadata:approve') &&
			hasScope(m.role, 'catalog:write')
	};
};

export const actions: Actions = {
	decide: async ({ locals, request }) => {
		const m = requireScope(locals, 'metadata:approve');
		requireScope(locals, 'catalog:write');
		if (!locals.user || locals.apiKey) error(403, 'A member must review this proposal.');
		const ctx = { orgId: m.orgId, actor: { kind: 'user' as const, id: locals.user.id } };
		const f = await formFields(request);
		return editAction('decide', f, () =>
			locals.db((tx) => decideProposal(tx, ctx, f.id, f.decision))
		);
	}
};
