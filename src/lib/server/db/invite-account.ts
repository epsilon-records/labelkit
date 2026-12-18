import type postgres from 'postgres';

// Auth owns this schema. Read only the identity, including pending invitations.
// Never pick an arbitrary account if multiple identities share the address.
export async function inviteAccountId(pool: postgres.ISql, email: string): Promise<string | null> {
	const rows = await pool<{ id: string }[]>`
		select id from auth.users where lower(email) = ${email} limit 2
	`;
	if (rows.length > 1) throw new Error('Ambiguous invitation address');
	return rows[0]?.id ?? null;
}
