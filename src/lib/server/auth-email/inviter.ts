import { createHmac, timingSafeEqual } from 'node:crypto';

// Supabase signs the webhook, but an account can edit its own metadata.
// Bind the attribution to this recipient and label with a separate message format.
export function inviterProof(secret: string, recipient: string, orgId: string, inviter: string) {
	return createHmac('sha256', secret)
		.update(JSON.stringify(['labelkit-invite-v1', recipient.trim().toLowerCase(), orgId, inviter]))
		.digest('hex');
}

export function verifiedInviter(
	secret: string,
	recipient: string,
	meta?: Record<string, unknown> | null
) {
	const { invited_by_email: email, invited_org_id: org, invited_by_proof: proof } = meta ?? {};
	if (
		typeof email !== 'string' ||
		typeof org !== 'string' ||
		typeof proof !== 'string' ||
		!/^[a-f0-9]{64}$/.test(proof)
	)
		return null;
	const expected = inviterProof(secret, recipient, org, email);
	return timingSafeEqual(Buffer.from(proof), Buffer.from(expected)) ? email : null;
}
