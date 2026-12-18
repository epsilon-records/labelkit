import type { SupabaseClient } from '@supabase/supabase-js';
import postgres from 'postgres';
import { expect, inject, it, vi } from 'vitest';
import { supabaseAuthAdmin } from '../auth-admin';
import { createTestDb } from '../test-db';
import { inviteAccountId } from './invite-account';

function invitation(address: string, lookup: (email: string) => Promise<string | null>) {
	const inviteUserByEmail = vi.fn();
	const admin = supabaseAuthAdmin({
		auth: {
			admin: {
				inviteUserByEmail,
				getUserById: async (id: string) => ({
					data: { user: { id, email: 'owner@example.test', email_confirmed_at: '2026-01-01' } }
				})
			}
		}
	} as unknown as SupabaseClient);
	const result = admin.invite(address, 'Label A', 'org-a', 'owner', lookup);
	return { result, inviteUserByEmail };
}

it('matches only the exact normalized address and refuses ambiguous identities', async () => {
	const { client } = await createTestDb();
	// The isolated catalogue template has no Auth schema.
	await client`create schema auth`;
	await client`create table auth.users (id uuid primary key default gen_random_uuid(), email text)`;
	const [known] =
		await client`insert into auth.users(email) values ('Known@Example.TEST') returning id`;
	await client`insert into auth.users(email) values (null), ('known2@example.test')`;
	await expect(inviteAccountId(client, 'known@example.test')).resolves.toBe(known.id);
	await expect(inviteAccountId(client, 'known_@example.test')).resolves.toBeNull();
	await client`insert into auth.users(email) values ('known@example.test')`;
	const ambiguous = invitation(' Known@Example.Test ', (email) => inviteAccountId(client, email));
	await expect(ambiguous.result).rejects.toThrow('Ambiguous');
	expect(ambiguous.inviteUserByEmail).not.toHaveBeenCalled();
});

// Only the local stack itself has Supabase's real Auth schema and grants.
// test-db.global.ts refuses non-local URLs before it provides adminUrl.
it('can read the Auth ID on the local stack without granting application roles access', async () => {
	const info = inject('testDb');
	if ('error' in info) throw new Error(info.error);
	const pool = postgres(info.adminUrl, { max: 1, prepare: false });
	try {
		const address = crypto.randomUUID() + '@example.test';
		await expect(inviteAccountId(pool, address)).resolves.toBeNull();
		const readers = await pool`
			select rolname from pg_roles
			where rolname in ('anon', 'authenticated', 'labelkit_app')
			and has_schema_privilege(oid, 'auth', 'usage')
			and has_column_privilege(oid, 'auth.users', 'email', 'select')
		`;
		expect(readers).toEqual([]);
		const denied = invitation(address, (email) =>
			pool.begin(async (tx) => {
				await tx`set local role labelkit_app`;
				return inviteAccountId(tx, email);
			})
		);
		await expect(denied.result).rejects.toMatchObject({ code: '42501' });
		expect(denied.inviteUserByEmail).not.toHaveBeenCalled();
	} finally {
		await pool.end();
	}
});
