import { error, redirect } from '@sveltejs/kit';
import { landOnLabel, rememberOrg } from '#lib/server/label-landing.js';
import { labelSessionsEnabled } from '#lib/server/label-sessions-env.js';
import type { RequestHandler } from './$types';

/** Switch the org the user acts in. Only orgs they belong to are accepted. */
export const POST: RequestHandler = async ({ request, locals, cookies }) => {
	const orgId = (await request.formData()).get('orgId');
	const member = locals.memberships.find((m) => m.orgId === orgId);
	if (!member) error(403, 'Not a member of that label.');
	if (labelSessionsEnabled()) {
		const next = await landOnLabel(locals, cookies, member);
		if (next) redirect(303, next);
	} else rememberOrg(cookies, member.orgId);
	redirect(303, '/');
};
