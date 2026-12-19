// Dependency-free so the isolated service can run this module directly with Node 24.
export class DomainError extends Error {
	readonly status: 400 | 403 | 409 | 502 | 503;
	constructor(status: 400 | 403 | 409 | 502 | 503, message: string) {
		super(message);
		this.status = status;
	}
}

const DOMAIN = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
/** Hosts LabelKit itself answers on, which no tenant may claim. */
const RESERVED = [/(^|\.)labelkit\.co$/, /(^|\.)netlify\.app$/, /(^|\.)supabase\.co$/];

/** " https://ERMS.Example.com/ " → "erms.example.com". Refuses anything that is not a hostname. */
export function parseDomain(input: string): string {
	const host = input
		.trim()
		.toLowerCase()
		.replace(/^https?:\/\//, '')
		.replace(/\/.*$/, '')
		.replace(/\.$/, '');
	if (!host || host.length > 253 || !DOMAIN.test(host)) {
		throw new DomainError(400, 'Enter a domain such as catalogue.yourlabel.com.');
	}
	if (RESERVED.some((r) => r.test(host))) {
		throw new DomainError(400, 'That domain belongs to LabelKit and cannot be used.');
	}
	return host;
}

export type ProvisionConfig = {
	labelSessions?: boolean;
	netlifyToken?: string;
	netlifySiteId?: string;
	supabaseToken?: string;
	supabaseProjectRef?: string;
	fetch?: typeof fetch;
};

// The path is covered by the HMAC. Old services only understand v1.
export const operationPath = '/operations';
export const operationVersion = (labelSessions = false) => (labelSessions ? 'v2' : 'v1');

const callbackUrl = (domain: string) => `https://${domain}/auth/callback`;

/**
 * Adds or removes a tenant domain where it has to exist outside the database: as a domain alias
 * on the LabelKit Netlify site (Netlify then issues its TLS certificate) and, only in legacy mode, as an allowed
 * redirect in Supabase Auth (or magic-link sign-in falls back to labelkit.co). Each change reads
 * the current list and writes it back with only this domain added or removed.
 */
export function provisioner(config: ProvisionConfig) {
	const http = config.fetch ?? fetch;
	const missing = [
		!config.netlifyToken && 'NETLIFY_API_TOKEN',
		!config.netlifySiteId && 'NETLIFY_SITE_ID',
		!config.labelSessions && !config.supabaseToken && 'SUPABASE_ACCESS_TOKEN',
		!config.labelSessions && !config.supabaseProjectRef && 'SUPABASE_PROJECT_REF'
	].filter(Boolean);

	async function call(url: string, token: string, init?: RequestInit) {
		const host = new URL(url).host;
		let res: Response;
		try {
			res = await http(url, {
				// Bounded, because the caller holds the provisioning lock (and a transaction) meanwhile.
				signal: AbortSignal.timeout(10_000),
				...init,
				redirect: 'error',
				headers: {
					authorization: `Bearer ${token}`,
					'content-type': 'application/json',
					...init?.headers
				}
			});
		} catch {
			throw new DomainError(502, `${host} did not answer.`);
		}
		if (!res.ok) throw new DomainError(502, `${host} answered HTTP ${res.status}.`);
		return res.json() as Promise<Record<string, unknown>>;
	}

	async function netlify(change: (aliases: string[]) => string[], removing?: string) {
		const url = `https://api.netlify.com/api/v1/sites/${config.netlifySiteId}`;
		const site = await call(url, config.netlifyToken!);
		// The site's primary domain is not an alias, and detaching it would take LabelKit itself
		// off the site. Refuse, so the domain stays on the retired list for an operator.
		if (removing && site.custom_domain === removing) {
			throw new DomainError(409, `${removing} is the site's primary domain on Netlify.`);
		}
		const aliases = (site.domain_aliases as string[] | undefined) ?? [];
		const next = change(aliases);
		if (next.length === aliases.length && next.every((a, i) => a === aliases[i])) return;
		await call(url, config.netlifyToken!, {
			method: 'PATCH',
			body: JSON.stringify({ domain_aliases: next })
		});
	}

	async function supabase(change: (allowed: string[]) => string[]) {
		const url = `https://api.supabase.com/v1/projects/${config.supabaseProjectRef}/config/auth`;
		const auth = await call(url, config.supabaseToken!);
		const allowed = String(auth.uri_allow_list ?? '')
			.split(',')
			.map((s) => s.trim())
			.filter(Boolean);
		const next = change(allowed);
		if (next.join(',') === allowed.join(',')) return;
		await call(url, config.supabaseToken!, {
			method: 'PATCH',
			body: JSON.stringify({ uri_allow_list: next.join(',') })
		});
	}

	return {
		configured: missing.length === 0,
		missing,
		async add(domain: string) {
			if (missing.length) {
				throw new DomainError(
					503,
					`Domain setup is not switched on for this site yet (missing ${missing.join(', ')}).`
				);
			}
			await netlify((a) => (a.includes(domain) ? a : [...a, domain]));
			if (!config.labelSessions)
				await supabase((a) => (a.includes(callbackUrl(domain)) ? a : [...a, callbackUrl(domain)]));
		},
		async remove(domain: string) {
			if (missing.length) return;
			await netlify((a) => a.filter((x) => x !== domain), domain);
			if (!config.labelSessions) await supabase((a) => a.filter((x) => x !== callbackUrl(domain)));
		}
	};
}
