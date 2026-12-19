import { createServer } from 'node:http';
import { createHmac, timingSafeEqual } from 'node:crypto';
import {
	DomainError,
	operationPath,
	operationVersion,
	parseDomain,
	provisioner
} from '../src/lib/server/domain-provider.ts';

/** @param {string} key
 * @param {import("../src/lib/server/domain-provider.ts").ProvisionConfig} config */
export function domainServer(key, config) {
	const provider = provisioner(config);
	if (!key || !provider.configured || !/^[a-f0-9]{64}$/.test(key))
		throw new Error('Missing domain service configuration');
	const seen = new Map();
	// One bucket for the single replica. Never trust a forwarded address as an identity.
	const burst = 60;
	let tokens = burst;
	let last = performance.now();
	let busy = false;
	/** @param {import("node:http").IncomingMessage} req
	 * @param {import("node:http").ServerResponse} res */
	async function handle(req, res) {
		/** @param {number} status */
		const respond = (status) => res.writeHead(status, { 'cache-control': 'no-store' }).end();
		const tick = performance.now();
		tokens = Math.min(burst, tokens + (tick - last) / 1000);
		last = tick;
		if (tokens < 1) {
			res.setHeader('retry-after', '1');
			return respond(429);
		}
		tokens--;
		const auth = /^Domain (\d{13}\.[a-f0-9-]{36})\.([a-f0-9]{64})$/.exec(
			req.headers.authorization ?? ''
		);
		if (req.method !== 'POST' || req.url !== operationPath || !auth) return respond(401);
		const [, stamp, signature] = auth;
		// Bound streamed requests too. The wire format is ASCII, so latin1 preserves each byte.
		if (req.headers['content-type'] !== 'text/plain') return respond(415);
		const maxBytes = 263; // v2/remove/ plus a 253-byte hostname
		if (Number(req.headers['content-length']) > maxBytes) return respond(413);
		let body = '';
		for await (const chunk of req) {
			if (body.length + chunk.length > maxBytes) return respond(413);
			body += chunk.toString('latin1');
		}
		const now = Date.now();
		const time = Number(stamp.split('.')[0]);
		const digest = createHmac('sha256', key)
			.update(stamp + ' POST ' + operationPath + '\n')
			.update(body, 'latin1')
			.digest();
		if (Math.abs(time - now) > 30000 || !timingSafeEqual(digest, Buffer.from(signature, 'hex')))
			return respond(401);
		for (const [id, expires] of seen) if (expires < now) seen.delete(id);
		if (seen.has(stamp)) return respond(401);
		seen.set(stamp, time + 30000);
		const match = /^(v1|v2)\/(add|remove)\/([a-z0-9.-]{1,253})$/.exec(body);
		if (!match) return respond(400);
		const [, version, action, domain] = match;
		if (version !== operationVersion(config.labelSessions)) return respond(503);
		try {
			if (parseDomain(domain) !== domain) return respond(400);
		} catch {
			return respond(400);
		}
		// A timed-out caller may release its database lock before our PATCH completes.
		if (busy) return respond(503);
		busy = true;
		try {
			if (action === 'add') await provider.add(domain);
			else await provider.remove(domain);
			res.setHeader('x-domain-operation', stamp);
			return respond(204);
		} catch (e) {
			return respond(e instanceof DomainError ? e.status : 502);
		} finally {
			busy = false;
		}
	}
	return createServer({ requestTimeout: 10000 }, (req, res) => {
		handle(req, res).catch(() => res.destroy());
	});
}

if (import.meta.main) {
	const env = process.env;
	if (env.LABEL_SESSIONS !== undefined && !['true', 'false'].includes(env.LABEL_SESSIONS))
		throw new Error('Invalid LABEL_SESSIONS');
	domainServer(env.DOMAIN_SERVICE_KEY ?? '', {
		labelSessions: env.LABEL_SESSIONS === 'true',
		netlifyToken: env.NETLIFY_API_TOKEN,
		netlifySiteId: env.NETLIFY_SITE_ID,
		supabaseToken: env.SUPABASE_ACCESS_TOKEN,
		supabaseProjectRef: env.SUPABASE_PROJECT_REF
	}).listen(Number(env.PORT ?? 8080));
}
