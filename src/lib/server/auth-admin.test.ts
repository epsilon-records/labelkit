import { describe, expect, it, vi } from 'vitest';
import type { SupabaseClient } from '@supabase/supabase-js';
import { authAdmin, InviteRefused, supabaseAuthAdmin } from './auth-admin';

vi.mock('$app/env/public', () => ({ PUBLIC_SUPABASE_URL: 'https://example.supabase.co' }));
vi.mock('$app/env/private', () => ({
	SUPABASE_SECRET_KEY: 'test-secret',
	SEND_EMAIL_HOOK_SECRET: 'test-hook'
}));

function fake(admin: Record<string, unknown>) {
	return {
		auth: {
			admin: {
				getUserById: async (id: string) => ({
					data: { user: { id, email: 'owner@example.test', email_confirmed_at: '2026-01-01' } }
				}),
				...admin
			}
		}
	} as unknown as SupabaseClient;
}

const missing = async () => null;

describe('Auth admin (invites)', () => {
	it('invites a new address with the label name for the email copy', async () => {
		const inviteUserByEmail = vi
			.fn()
			.mockResolvedValue({ data: { user: { id: 'new-user' } }, error: null });
		const out = await supabaseAuthAdmin(fake({ inviteUserByEmail })).invite(
			'  Someone@Example.TEST ',
			'Label A',
			'org-a',
			'owner',
			missing
		);
		expect(out).toEqual({ userId: 'new-user', emailed: true });
		expect(inviteUserByEmail).toHaveBeenCalledWith('someone@example.test', {
			data: {
				invited_org_name: 'Label A',
				invited_org_id: 'org-a',
				invited_by_email: 'owner@example.test',
				invited_by_proof: expect.stringMatching(/^[a-f0-9]{64}$/)
			}
		});
	});

	it.each([
		null,
		{ id: 'owner', email: 'unconfirmed@example.test' },
		{ id: 'other', email: 'other@example.test', email_confirmed_at: '2026-01-01' }
	])('refuses missing, unconfirmed or mismatched owners before discovery (%j)', async (user) => {
		const inviteUserByEmail = vi.fn();
		const lookup = vi.fn();
		const admin = supabaseAuthAdmin(
			fake({ inviteUserByEmail, getUserById: async () => ({ data: { user } }) })
		);
		await expect(
			admin.invite('new@example.test', 'A', 'a', 'owner', lookup)
		).rejects.toBeInstanceOf(InviteRefused);
		expect(lookup).not.toHaveBeenCalled();
		expect(inviteUserByEmail).not.toHaveBeenCalled();
	});

	it('finds an existing account without sending anything', async () => {
		const inviteUserByEmail = vi.fn();
		const lookup = vi.fn().mockResolvedValue('known');
		const out = await supabaseAuthAdmin(fake({ inviteUserByEmail })).invite(
			' Known@Example.TEST ',
			'Label A',
			'org-a',
			'owner',
			lookup
		);
		expect(lookup).toHaveBeenCalledExactlyOnceWith('known@example.test');
		expect(out).toEqual({ userId: 'known', emailed: false });
		expect(inviteUserByEmail).not.toHaveBeenCalled();
	});

	it('reuses a pending account from another label without resending its stored copy', async () => {
		const pending = {
			id: 'pending',
			email: 'pending@example.test',
			email_confirmed_at: null,
			user_metadata: { invited_org_name: 'Label A' }
		};
		// Mirrors Auth: inviting an existing unconfirmed user succeeds but sends the
		// stored Label A metadata, not the request's Label B data. Never call this path.
		const sent: unknown[] = [];
		const inviteUserByEmail = vi.fn(async () => {
			sent.push(pending.user_metadata);
			return { data: { user: pending }, error: null };
		});

		const out = await supabaseAuthAdmin(fake({ inviteUserByEmail })).invite(
			'pending@example.test',
			'Label B',
			'org-b',
			'owner',
			async () => pending.id
		);
		expect(out).toEqual({ userId: 'pending', emailed: false });
		expect(inviteUserByEmail).not.toHaveBeenCalled();
		expect(sent).toEqual([]);
		expect(pending.user_metadata).toEqual({ invited_org_name: 'Label A' });
	});

	it('does not send when account lookup fails', async () => {
		const inviteUserByEmail = vi.fn();
		const lookup = vi.fn().mockRejectedValue(new Error('unavailable'));
		await expect(
			supabaseAuthAdmin(fake({ inviteUserByEmail })).invite(
				'a@example.test',
				'A',
				'a',
				'owner',
				lookup
			)
		).rejects.toThrow('unavailable');
		expect(inviteUserByEmail).not.toHaveBeenCalled();
	});

	it('rechecks once after a concurrent invitation and propagates unresolved provider errors', async () => {
		const error = { status: 422, code: 'email_exists' };
		const inviteUserByEmail = vi.fn().mockResolvedValue({ data: { user: null }, error });
		const admin = supabaseAuthAdmin(fake({ inviteUserByEmail }));
		const lookup = vi.fn().mockResolvedValueOnce(null).mockResolvedValueOnce('known');
		await expect(admin.invite('a@example.test', 'A', 'a', 'owner', lookup)).resolves.toEqual({
			userId: 'known',
			emailed: false
		});
		expect(lookup).toHaveBeenCalledTimes(2);
		await expect(admin.invite('a@example.test', 'A', 'a', 'owner', missing)).rejects.toBe(error);
	});

	it('leaves failed or missing member lookups unknown', async () => {
		const getUserById = vi
			.fn()
			.mockResolvedValue({ data: { user: null }, error: new Error('unavailable') });
		expect(await supabaseAuthAdmin(fake({ getUserById })).accounts(['a'])).toEqual(new Map());
	});

	it('turns a rate limit into a message the owner can act on', async () => {
		const inviteUserByEmail = vi
			.fn()
			.mockResolvedValue({ data: { user: null }, error: { status: 429 } });
		await expect(
			supabaseAuthAdmin(fake({ inviteUserByEmail })).invite(
				'a@example.test',
				'Label A',
				'org-a',
				'owner',
				missing
			)
		).rejects.toBeInstanceOf(InviteRefused);
	});

	it('reads address and last sign-in per member', async () => {
		const getUserById = vi.fn(async (id: string) => ({
			data: {
				user: { id, email: `${id}@example.test`, last_sign_in_at: id === 'a' ? '2026-01-01' : null }
			}
		}));
		const out = await supabaseAuthAdmin(fake({ getUserById })).accounts(['a', 'b']);
		expect(out.get('a')).toEqual({ email: 'a@example.test', lastSignInAt: '2026-01-01' });
		expect(out.get('b')).toEqual({ email: 'b@example.test', lastSignInAt: null });
	});
});

it('keeps the limited invite deadline on the Auth request and off the shared client', async () => {
	const controller = new AbortController();
	const shared = authAdmin();
	const limited = authAdmin(controller.signal);
	const request = vi
		.fn()
		.mockImplementationOnce(() =>
			Response.json({
				id: '00000000-0000-4000-8000-0000000000a1',
				email: 'owner@example.test',
				email_confirmed_at: '2026-01-01'
			})
		)
		.mockResolvedValueOnce(Response.json({ id: 'new-user' }));
	vi.stubGlobal('fetch', request);
	try {
		await expect(
			limited!.invite(
				'new@example.test',
				'Label A',
				'org-a',
				'00000000-0000-4000-8000-0000000000a1',
				missing
			)
		).resolves.toEqual({
			userId: 'new-user',
			emailed: true
		});
		expect(request).toHaveBeenCalledTimes(2);
		for (const [, init] of request.mock.calls) expect(init.signal).toBe(controller.signal);
		controller.abort();
		expect(authAdmin()).toBe(shared);
		expect(limited).not.toBe(shared);
	} finally {
		vi.unstubAllGlobals();
	}
});
