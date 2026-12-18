import { fail } from '@sveltejs/kit';
import {
	API_KEY_SCOPES,
	ApiKeyError,
	createApiKey,
	listApiKeys,
	revokeApiKey
} from '#lib/server/api-keys.js';
import { requireScope } from '#lib/server/guard.js';
import type { Actions, PageServerLoad } from './$types';

/** API keys for the public /v1 API (EPSILON-137), for the label's owners. */
export const load: PageServerLoad = async ({ locals }) => {
	const m = requireScope(locals, 'roles:manage');
	const keys = await locals.db((tx) => listApiKeys(tx, m.orgId));
	return {
		orgId: m.orgId,
		orgName: m.orgName,
		keys,
		scopes: API_KEY_SCOPES.filter(
			(scope) => scope !== 'catalog:write' && scope !== 'webhooks:manage'
		)
	};
};

export const actions: Actions = {
	create: async ({ request, locals, setHeaders }) => {
		const m = requireScope(locals, 'roles:manage');
		const form = await request.formData();
		const name = String(form.get('name') ?? '');
		const scopes = form.getAll('scopes').map(String);
		if (scopes.includes('webhooks:manage'))
			return fail(400, { error: 'Use the webhook grant for this label.', name });
		if (form.has('webhook')) {
			if (form.get('webhook') !== m.orgId)
				return fail(403, { error: 'Reload this label before granting webhook access.', name });
			scopes.push('webhooks:manage');
		}
		const trustedIntegration = form.has('integration');
		if (trustedIntegration && form.get('integration') !== m.orgId)
			return fail(403, { error: 'Reload this label before granting catalogue access.', name });
		if (trustedIntegration) scopes.push('catalog:write');
		try {
			const created = await locals.db((tx) =>
				createApiKey(tx, m.orgId, { name, scopes, trustedIntegration })
			);
			// The only time the key is ever shown.
			setHeaders({ 'cache-control': 'private, no-store' });
			return { created: { key: created.key, prefix: created.prefix, name: name.trim() } };
		} catch (e) {
			if (e instanceof ApiKeyError) return fail(e.status, { error: e.message, name });
			throw e;
		}
	},
	revoke: async ({ request, locals }) => {
		const m = requireScope(locals, 'roles:manage');
		const id = String((await request.formData()).get('id') ?? '');
		try {
			await locals.db((tx) => revokeApiKey(tx, m.orgId, id));
			return { revoked: true };
		} catch (e) {
			if (e instanceof ApiKeyError) return fail(e.status, { error: e.message });
			throw e;
		}
	}
};
