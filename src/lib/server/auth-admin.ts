import { createClient, type SupabaseClient } from '@supabase/supabase-js';
import { PUBLIC_SUPABASE_URL } from '$app/env/public';
import { inviterProof } from './auth-email/inviter';
import { SEND_EMAIL_HOOK_SECRET, SUPABASE_SECRET_KEY } from '$app/env/private';

/**
 * The one place ERMS holds Supabase's secret (service-role) key: the Auth admin API, for member
 * invites (EPSILON-87). It is deliberately narrow.
 *
 * - Auth only. This client never queries tables: every catalogue read and write still goes
 *   through `locals.db` as `labelkit_app` under RLS. The key bypasses RLS, so it must not grow into a
 *   second database path.
 * - Two calls: invite an address and read the email and
 *   last sign-in of an org's members for the members page. The hook supplies the private ID lookup.
 * - Server only. `$app/env/private` cannot reach the browser, and `auth-admin-access.test.ts`
 *   fails if any file other than the members route imports this module.
 *
 * Why the admin API at all: an invite has to create the account (the login page refuses to,
 * `shouldCreateUser: false`) and only the admin API sends Supabase's invite email, through the
 * same SMTP sender as sign-in (decisions 0004, 0021). The email copy names the recipient's own
 * label from `invited_org_name`, and the Send Email hook picks the sender from `invited_org_id`
 * (src/lib/server/auth-email/, EPSILON-147).
 */

export type InviteResult = {
	userId: string;
	/** False when reusing an existing account, including a pending invitation; no mail is resent. */
	emailed: boolean;
};

export type MemberAccount = { email: string | null; lastSignInAt: string | null };

export interface AuthAdmin {
	invite(
		email: string,
		orgName: string,
		orgId: string,
		inviterId: string,
		findByEmail: NonNullable<App.Locals['findInviteAccount']>
	): Promise<InviteResult>;
	accounts(userIds: string[]): Promise<Map<string, MemberAccount>>;
}

/** A refusal from Supabase Auth that the owner can act on (bad address, rate limit). */
export class InviteRefused extends Error {}

export function supabaseAuthAdmin(client: SupabaseClient): AuthAdmin {
	const admin = client.auth.admin;

	return {
		async invite(rawEmail, orgName, orgId, inviterId, findByEmail) {
			const email = rawEmail.trim().toLowerCase();
			// Label-domain sessions carry only an ID. Resolve the same confirmed address
			// for every session, before branching on whether the recipient exists.
			const actor = await admin.getUserById(inviterId);
			const owner = actor.data?.user;
			if (actor.error || owner?.id !== inviterId || !owner.email_confirmed_at || !owner.email) {
				throw new InviteRefused('Could not verify your account email. Sign in again and retry.');
			}
			// Supabase resends to pending users with their stored metadata. Reuse every
			// existing account without resending or overwriting shared account metadata.
			const existing = await findByEmail(email);
			if (existing) return { userId: existing, emailed: false };
			const { data, error } = await admin.inviteUserByEmail(email, {
				// The org id lets the Send Email hook pick the inviting org's sender (EPSILON-147).
				data: {
					invited_org_name: orgName,
					invited_org_id: orgId,
					invited_by_email: owner.email,
					...(SEND_EMAIL_HOOK_SECRET
						? { invited_by_proof: inviterProof(SEND_EMAIL_HOOK_SECRET, email, orgId, owner.email) }
						: {})
				}
			});
			if (!error && data.user) return { userId: data.user.id, emailed: true };

			if (error?.code === 'email_exists' || error?.status === 422) {
				const userId = await findByEmail(email);
				if (userId) return { userId, emailed: false };
			}
			if (error?.status === 429) {
				throw new InviteRefused(
					'Too many emails were sent recently. Wait a while, then invite again.'
				);
			}
			if (error?.status === 400) {
				throw new InviteRefused('Supabase refused that address. Check it and try again.');
			}
			throw error ?? new Error('invite returned no user');
		},

		async accounts(userIds) {
			const out = new Map<string, MemberAccount>();
			const rows = await Promise.all(userIds.map((id) => admin.getUserById(id)));
			rows.forEach(({ data, error }, i) => {
				// A failed lookup is unknown, never evidence of an unsigned-in account.
				if (error || !data.user) return;
				out.set(userIds[i], {
					email: data.user?.email ?? null,
					lastSignInAt: data.user?.last_sign_in_at ?? null
				});
			});
			return out;
		}
	};
}

let instance: AuthAdmin | null | undefined;

/** The admin client, or null when this deploy has no secret key (invites are then off). */
export function authAdmin(signal?: AbortSignal): AuthAdmin | null {
	// Never cache a request's deadline on the shared account lookup client.
	if (!signal && instance !== undefined) return instance;
	const admin = SUPABASE_SECRET_KEY
		? supabaseAuthAdmin(
				createClient(PUBLIC_SUPABASE_URL, SUPABASE_SECRET_KEY, {
					global: signal
						? { fetch: (input, init) => fetch(input, { ...init, signal }) }
						: undefined,
					auth: { autoRefreshToken: false, persistSession: false, detectSessionInUrl: false }
				})
			)
		: null;
	if (!signal) instance = admin;
	return admin;
}
