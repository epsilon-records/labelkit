import { getDomain } from 'tldts';
import type { KeyRing } from '../audiokit-credentials';
import type { OrgAuthSender } from '../db/schema';
import { DomainError, parseDomain } from '../domain-provider';
import { sealSenderKey } from './branding';

/** Only a bare hostname. Portal setup also accepts URLs, which aren't sender domains. */
export function senderDomain(input: string): string | null {
	const value = input.trim();
	if (!/^[a-zA-Z0-9.-]+$/.test(value) || value.endsWith('.')) return null;
	try {
		const domain = parseDomain(value);
		return getDomain(domain, { allowPrivateDomains: true }) ? domain : null;
	} catch (error) {
		if (error instanceof DomainError) return null;
		throw error;
	}
}

type Claim = { orgId: string; domain: string };

// Server-only evidence. The adapter must independently check a fresh label-specific
// challenge and provider verification, then attest the scope of the actual secret.
// A verified domain in a shared account alone is never evidence of tenant control.
type SenderVerifier = (claim: Readonly<Claim>) => Promise<{
	control: Claim & { verified: boolean };
	provider: { domain: string; verified: boolean };
	key: { domain: string; permission: string; secret: string };
} | null>;

/**
 * Prepare only. Never accept evidence from form data or return this row to a page.
 * A future writer must recheck owner, pending claim and version in one transaction
 * and rely on org_auth_senders_domain_key for exclusivity. Never upsert by domain.
 * A failed check must leave any existing sender untouched.
 */
export async function prepareSender(
	orgId: string,
	input: string,
	ring: KeyRing,
	verify: SenderVerifier
): Promise<Omit<OrgAuthSender, 'createdAt'> | null> {
	const domain = senderDomain(input);
	if (!orgId || !domain) return null;
	try {
		const proof = await verify({ orgId, domain });
		if (
			!proof ||
			proof.control.verified !== true ||
			proof.control.orgId !== orgId ||
			proof.control.domain !== domain ||
			proof.provider.domain !== domain ||
			proof.provider.verified !== true ||
			proof.key.domain !== domain ||
			proof.key.permission !== 'sending_access' ||
			typeof proof.key.secret !== 'string' ||
			!/^\S+$/.test(proof.key.secret)
		)
			return null;
		return { orgId, domain, resendKeySealed: sealSenderKey(ring, orgId, domain, proof.key.secret) };
	} catch {
		// Provider errors can contain credentials. Do not propagate them.
		return null;
	}
}
