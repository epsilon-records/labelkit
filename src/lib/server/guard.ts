import { error } from '@sveltejs/kit';
import { hasScope, type Scope } from './rbac';

/** Org membership plus a scope check for a server load or action. Throws 403 otherwise. */
export function requireScope(locals: App.Locals, scope: Scope) {
	const m = locals.membership;
	if (!m) error(403, 'You are not a member of an organisation yet.');
	// Interactive routes only. Scoped integration creates go through /v1 and its own checks.
	if (m.role === 'agent' || locals.apiKey) error(403, 'A human session is required.');
	if (!hasScope(m.role, scope)) error(403, `Your role (${m.role}) does not allow ${scope}.`);
	return m;
}
