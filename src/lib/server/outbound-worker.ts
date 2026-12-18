import { createHmac } from 'node:crypto';
import { lookup } from 'node:dns/promises';
import { BlockList, isIP } from 'node:net';
import { request, type RequestOptions } from 'node:https';
import type postgres from 'postgres';
import { type KeyRing, openWithAad } from './audiokit-credentials';
import { endpoint, webhookAad } from './outbound-endpoint';

// Fail closed on special-use space, including transition networks, metadata
// services and IPv4-mapped IPv6. Only IPv6 global unicast is eligible.
const excluded = new BlockList();
for (const cidr of [
	'0.0.0.0/8',
	'10.0.0.0/8',
	'100.64.0.0/10',
	'127.0.0.0/8',
	'169.254.0.0/16',
	'172.16.0.0/12',
	'192.0.0.0/24',
	'192.0.2.0/24',
	'192.31.196.0/24',
	'192.52.193.0/24',
	'192.88.99.0/24',
	'192.168.0.0/16',
	'192.175.48.0/24',
	'198.18.0.0/15',
	'198.51.100.0/24',
	'203.0.113.0/24',
	'224.0.0.0/3',
	'168.63.129.16/32',
	'2001::/23',
	'2001:db8::/32',
	'2002::/16',
	'2620:4f:8000::/48',
	'3fff::/20'
]) {
	const [address, bits] = cidr.split('/');
	excluded.addSubnet(address, Number(bits), isIP(address) === 6 ? 'ipv6' : 'ipv4');
}
const globalV6 = new BlockList();
globalV6.addSubnet('2000::', 3, 'ipv6');
export function publicAddress(ip: string) {
	if (ip.includes('%')) return false;
	if (isIP(ip) === 4) return !excluded.check(ip, 'ipv4');
	return isIP(ip) === 6 && globalV6.check(ip, 'ipv6') && !excluded.check(ip, 'ipv6');
}

type Job = {
	id: string;
	lease: string;
	org: string;
	subscription: string;
	endpoint: string;
	sealed: string;
	body: string;
};
type Transport = {
	resolve: (host: string) => Promise<string[]>;
	post: (options: RequestOptions, body: string) => Promise<number>;
};
const httpsTransport: Transport = {
	async resolve(host) {
		return (await lookup(host, { all: true })).map((row) => row.address);
	},
	post(options, body) {
		return new Promise((resolve, reject) => {
			// Node HTTPS does not follow redirects. Do not retain response bodies.
			const req = request(options, (res) => {
				resolve(res.statusCode ?? 0);
				res.destroy();
			});
			req.once('error', reject);
			req.end(body);
		});
	}
};
export async function deliver(
	job: Job,
	ring: KeyRing,
	current: () => Promise<boolean>,
	transport: Transport = httpsTransport
) {
	const url = endpoint(job.endpoint);
	if (!url) throw new Error('Invalid endpoint');
	const { hostname, pathname } = new URL(url);
	const signal = AbortSignal.timeout(10000);
	const addresses = await Promise.race([
		transport.resolve(hostname),
		new Promise<never>((_, reject) =>
			signal.addEventListener('abort', () => reject(new Error('DNS timeout')), { once: true })
		)
	]);
	if (!addresses.length || !addresses.every(publicAddress)) throw new Error('Unsafe address');
	const secret = openWithAad(ring, job.sealed, webhookAad(job.org, job.subscription));
	if (!(await current())) return null;
	signal.throwIfAborted();
	const timestamp = Math.floor(Date.now() / 1000).toString();
	const signature = createHmac('sha256', secret)
		.update(timestamp + '.' + job.body)
		.digest('hex');
	// The socket connects to the validated literal. Only TLS and Host use the name.
	return transport.post(
		{
			hostname: addresses[0],
			servername: hostname,
			port: 443,
			method: 'POST',
			path: pathname,
			agent: false,
			rejectUnauthorized: true,
			signal,
			headers: {
				Host: hostname,
				'Content-Type': 'application/json',
				'Content-Length': Buffer.byteLength(job.body),
				'X-LabelKit-Timestamp': timestamp,
				'X-LabelKit-Signature': signature
			}
		},
		job.body
	);
}

export async function runOutboundWorker(
	db: postgres.ReservedSql,
	ring: KeyRing,
	transport: Transport = httpsTransport,
	limit = 20
) {
	for (let i = 0; i < limit; i++) {
		const [row] = await db`select outbound.claim() as job`;
		const job = row.job as Job | null;
		if (!job) return;
		if (!job.id) continue;
		const current = async () => {
			const [result] = await db`select outbound.current_delivery(${job.id},${job.lease}) as active`;
			return result.active === true;
		};
		// Persist only the HTTP status. Errors may contain URLs or local network details.
		const code = await deliver(job, ring, current, transport).catch(() => null);
		await db`select outbound.finish(${job.id},${job.lease},${code})`;
	}
}
