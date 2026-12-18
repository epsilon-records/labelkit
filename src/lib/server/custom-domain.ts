import { resolveTxt } from 'node:dns/promises';
import { sql } from 'drizzle-orm';
import { getDomain } from 'tldts';
import { DomainError } from './domain-provider.js';
export { DomainError, parseDomain } from './domain-provider.js';
import type { Database } from './audit';

/**
 * Self-serve custom domains (knowledge labelkit 0034, 0036). Any label's owners can serve the label
 * on their own domain:
 *
 *   1. request: the owner enters a domain; app.request_org_domain stores it with a token.
 *   2. DNS: the owner adds a TXT record at _labelkit-verify.<domain> holding the token, and points
 *      the domain at the LabelKit site (CNAME, or A records for an apex domain).
 *   3. verify: the app reads the TXT record, provisions the domain (Netlify alias, which brings
 *      TLS, plus the Supabase Auth callback only with label sessions off), then app.activate_org_domain makes it the label's
 *      custom_domain. Branding, sign-in and the tab icon then follow on that host.
 *
 * No domain is special-cased: Epsilon's own goes through the same steps as any other label's.
 */

/** The LabelKit site a tenant domain points at, for the DNS instructions. */
export const ROUTING = {
	cname: 'labelkit.netlify.app',
	/** Netlify's load balancer, for apex domains that cannot have a CNAME. */
	apexA: '75.2.60.5'
} as const;

export const TXT_PREFIX = '_labelkit-verify';
export const txtName = (domain: string) => `${TXT_PREFIX}.${domain}`;
export const txtValue = (token: string) => `labelkit-verify=${token}`;

/**
 * True for a registrable domain with no subdomain part (example.com, yourlabel.co.uk), which
 * cannot have a CNAME and needs an A record instead. Uses the public suffix list, so a multi-part
 * suffix such as co.uk is not mistaken for the label's own name.
 */
export const isApex = (domain: string) => getDomain(domain) === domain;

type ResolveTxt = (name: string) => Promise<string[][]>;

/** Whether _labelkit-verify.<domain> holds this token. A missing record is false, not an error. */
export async function hasVerificationRecord(
	domain: string,
	token: string,
	resolve: ResolveTxt = resolveTxt
): Promise<boolean> {
	try {
		const records = await resolve(txtName(domain));
		return records.some((chunks) => chunks.join('').trim() === txtValue(token));
	} catch (e) {
		const code = (e as { code?: string }).code;
		if (code === 'ENOTFOUND' || code === 'ENODATA' || code === 'ESERVFAIL') return false;
		throw e;
	}
}

const codeOf = (e: unknown) =>
	(e as { code?: string })?.code ?? (e as { cause?: { code?: string } })?.cause?.code;

/** Maps the domain functions' SQLSTATEs to messages for the settings page. */
async function run<T>(fn: () => Promise<T>): Promise<T> {
	try {
		return await fn();
	} catch (e) {
		const code = codeOf(e);
		if (code === '42501') throw new DomainError(403, 'Only an owner can change the domain.');
		if (code === '23505') throw new DomainError(409, 'That domain belongs to another label.');
		if (code === '22023') throw new DomainError(409, 'Request the domain again, then verify it.');
		throw e;
	}
}

export function requestDomain(tx: Database, orgId: string, domain: string) {
	return run(async () => {
		const rows = (await tx.execute(
			sql`select app.request_org_domain(${orgId}::uuid, ${domain}) as token`
		)) as unknown as Array<{ token: string }>;
		return rows[0].token;
	});
}

/**
 * Marks the verified request as being provisioned, after its TXT record has proved control of the
 * domain. Only then may a cancelled or replaced request be retired and its name taken off Netlify
 * and Supabase Auth. Refuses (409) if the request no longer carries the verified token.
 */
export function beginProvisioning(tx: Database, orgId: string, domain: string, token: string) {
	return run(() =>
		tx.execute(sql`select app.begin_domain_provisioning(${orgId}::uuid, ${domain}, ${token})`)
	);
}

/** Activates the request only if it still carries the token whose TXT record was checked. */
export function activateDomain(tx: Database, orgId: string, domain: string, token: string) {
	return run(() =>
		tx.execute(sql`select app.activate_org_domain(${orgId}::uuid, ${domain}, ${token})`)
	);
}

export function failDomain(tx: Database, orgId: string, domain: string, reason: string) {
	return run(() =>
		tx.execute(sql`select app.fail_org_domain(${orgId}::uuid, ${domain}, ${reason})`)
	);
}

export function removeDomain(tx: Database, orgId: string) {
	return run(async () => {
		const rows = (await tx.execute(
			sql`select app.remove_org_domain(${orgId}::uuid) as domain`
		)) as unknown as Array<{ domain: string | null }>;
		return rows[0].domain;
	});
}

export function cancelDomainRequest(tx: Database, orgId: string) {
	return run(() => tx.execute(sql`select app.cancel_org_domain_request(${orgId}::uuid)`));
}

/**
 * Serialises changes to the Netlify alias list and the Supabase Auth redirect list. Both APIs take
 * the whole list, so two owners provisioning at once would otherwise each write back a list
 * without the other's domain. The lock is transaction-scoped: it is released when `tx` ends.
 */
export async function lockProvisioning(tx: Database) {
	await tx.execute(sql`select pg_advisory_xact_lock(hashtext('labelkit:domain-provisioning'))`);
}

export type Provisioner = {
	configured: boolean;
	add(domain: string): Promise<void>;
	remove(domain: string): Promise<void>;
};

/**
 * Takes the label's retired domains off Netlify and Supabase Auth and off the retired list. A
 * domain some label serves again is only taken off the list. A failed removal stays on it, to be
 * retried by the next domain action or the page's retry button; without provisioning tokens
 * nothing is removed and everything stays. Call with the provisioning lock held. Returns the
 * domains still waiting.
 */
export async function cleanUpRetiredDomains(
	tx: Database,
	orgId: string,
	provision: Pick<Provisioner, 'configured' | 'remove'>
): Promise<string[]> {
	const retired = await run(
		async () =>
			(await tx.execute(
				sql`select domain, in_use from app.retired_org_domains(${orgId}::uuid)`
			)) as unknown as Array<{ domain: string; in_use: boolean }>
	);
	const waiting: string[] = [];
	for (const { domain, in_use } of retired) {
		if (!in_use) {
			if (!provision.configured) {
				waiting.push(domain);
				continue;
			}
			try {
				await provision.remove(domain);
			} catch (e) {
				if (!(e instanceof DomainError)) throw e;
				waiting.push(domain);
				continue;
			}
		}
		await run(() => tx.execute(sql`select app.clear_retired_domain(${orgId}::uuid, ${domain})`));
	}
	return waiting;
}
