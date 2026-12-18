import type { Cookies } from '@sveltejs/kit';
import { and, eq, isNull } from 'drizzle-orm';
import { orgs } from './db/schema';
import { labelHostFrom } from './label-host';
import { ORG_COOKIE, type Membership } from './org';

export function rememberOrg(cookies: Cookies, orgId: string) {
	cookies.set(ORG_COOKIE, orgId, {
		path: '/',
		httpOnly: true,
		sameSite: 'lax',
		maxAge: 60 * 60 * 24 * 365
	});
}

// 0054: a per-person preference, never an authority. The caller selects from the
// current RLS memberships. /go rechecks both membership and domain before minting.
export async function landOnLabel(locals: App.Locals, cookies: Cookies, member: Membership) {
	rememberOrg(cookies, member.orgId);
	if (!member.onboardedAt || member.closedAt) return null;
	if (locals.user?.user_metadata?.last_org_id !== member.orgId) {
		// A preference write failure must not block sign-in. The browser still has erms_org.
		try {
			const { error } = await locals.supabase.auth.updateUser({
				data: { last_org_id: member.orgId }
			});
			if (error) throw error;
		} catch {
			console.warn('Could not save last-used label');
		}
	}
	// 0032: custom_domain is the verified, provisioned host. domain_status can
	// describe a pending replacement, which must never receive the handoff.
	const [row] = await locals.db((tx) =>
		tx
			.select({ host: orgs.customDomain })
			.from(orgs)
			.where(and(eq(orgs.id, member.orgId), isNull(orgs.closedAt)))
			.limit(1)
	);
	const host = labelHostFrom(row?.host);
	return host ? '/go/' + host + '?org=' + encodeURIComponent(member.orgId) : null;
}
