import { createHmac } from 'node:crypto';
import type { RequestOptions } from 'node:https';
import { expect, it, vi } from 'vitest';
import { parseKeyRing, sealWithAad } from './audiokit-credentials';
import { webhookAad } from './outbound-endpoint';
import { deliver, publicAddress } from './outbound-worker';

const ring = parseKeyRing('test:' + Buffer.alloc(32, 3).toString('base64'));
const job = {
	id: 'id',
	lease: 'lease',
	org: 'org',
	subscription: 'sub',
	endpoint: 'https://hooks.example.test/a%20b',
	body: '{"id":"test"}',
	sealed: sealWithAad(ring, 'synthetic', webhookAad('org', 'sub'))
};
const active = async () => true;
it('blocks non-public, mapped, transition, metadata and malformed answers', () => {
	for (const ip of [
		'',
		'10.2.3.4',
		'192.168.1.1',
		'172.31.0.1',
		'100.64.0.1',
		'169.254.169.254',
		'168.63.129.16',
		'127.0.0.1',
		'0.0.0.0',
		'224.1.1.1',
		'198.18.0.1',
		'::1',
		'::',
		'fc00::1',
		'fe80::1',
		'::ffff:7f00:1',
		'64:ff9b::a00:1',
		'2002:7f00:1::1',
		'2001:db8::1',
		'2001::1',
		'ff00::1',
		'2606:4700::1%lo'
	])
		expect(publicAddress(ip), ip).toBe(false);
	expect(publicAddress('2606:4700::1')).toBe(true);
});
it('pins the socket, signs exact bytes and never follows a redirect or reuses DNS', async () => {
	const resolve = vi.fn().mockResolvedValueOnce(['8.8.8.8']).mockResolvedValueOnce(['127.0.0.1']);
	const post = vi.fn(async (options: RequestOptions, body: string) => {
		expect(options).toMatchObject({
			hostname: '8.8.8.8',
			servername: 'hooks.example.test',
			agent: false,
			path: '/a%20b',
			rejectUnauthorized: true
		});
		expect(body).toBe(job.body);
		const headers = options.headers as Record<string, string>;
		expect(headers.Host).toBe('hooks.example.test');
		expect(headers['X-LabelKit-Signature']).toBe(
			createHmac('sha256', 'synthetic')
				.update(headers['X-LabelKit-Timestamp'] + '.' + body)
				.digest('hex')
		);
		return 302;
	});
	expect(await deliver(job, ring, active, { resolve, post })).toBe(302);
	await expect(deliver(job, ring, active, { resolve, post })).rejects.toThrow('Unsafe');
	expect(post).toHaveBeenCalledTimes(1);
});
it('fails closed on mixed answers, invalid keys, disabled subscriptions and unsafe URLs', async () => {
	const post = vi.fn();
	const resolve = async () => ['8.8.8.8'];
	await expect(
		deliver(job, ring, active, { resolve: async () => ['8.8.8.8', '::1'], post })
	).rejects.toThrow();
	await expect(
		deliver({ ...job, org: 'other' }, ring, active, { resolve, post })
	).rejects.toThrow();
	await expect(
		deliver({ ...job, endpoint: 'http://example.test' }, ring, active, { resolve, post })
	).rejects.toThrow();
	expect(await deliver(job, ring, async () => false, { resolve, post })).toBeNull();
	expect(post).not.toHaveBeenCalled();
});
