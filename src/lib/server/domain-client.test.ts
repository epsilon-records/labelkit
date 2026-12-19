import { once } from 'node:events';
import { describe, it, expect, vi } from 'vitest';
import { domainServer } from '../../../domain-service/service.mjs';
import { remoteProvisioner } from './domain-client';

const origin = 'https://service.example';
const key = 'a'.repeat(64);
const domain = 'tenant.example.com';
const config = {
	netlifyToken: 'fake-netlify',
	supabaseToken: 'fake-supabase',
	netlifySiteId: 'site',
	supabaseProjectRef: 'project'
};

describe('isolated provisioning', () => {
	it('rejects partial, insecure and ambiguous configurations', async () => {
		for (const url of [
			undefined,
			'http://service.example',
			origin + '/path',
			origin + '@elsewhere.example'
		]) {
			expect(remoteProvisioner(url, key).configured).toBe(false);
		}
		expect(remoteProvisioner(origin).configured).toBe(false);
		expect(() => domainServer(key, { ...config, supabaseToken: '' })).toThrow();
		const http = vi.fn();
		await expect(remoteProvisioner(origin, key, http).add('api.labelkit.co')).rejects.toMatchObject(
			{ status: 400 }
		);
		expect(http).not.toHaveBeenCalled();
	});
	it('requires an operation acknowledgement and never relays upstream text', async () => {
		for (const response of [
			new Response(null, { status: 204 }),
			new Response('private', { status: 500 })
		]) {
			await expect(
				remoteProvisioner(origin, key, async () => response).add(domain)
			).rejects.toMatchObject({ status: 502, message: 'Domain setup failed. Please retry.' });
		}
	});
	it.each([true, false])(
		'rejects mismatched signed requests before provider calls (service scoped=%s)',
		async (labelSessions) => {
			const provider = vi.fn(async (_input: RequestInfo | URL) =>
				Response.json({ domain_aliases: [] })
			);
			const server = domainServer(key, {
				...config,
				labelSessions,
				supabaseToken: labelSessions ? undefined : config.supabaseToken,
				fetch: provider
			});
			server.listen(0, '127.0.0.1');
			await once(server, 'listening');
			try {
				const address = server.address();
				if (!address || typeof address === 'string') throw new Error('Expected TCP');
				const http: typeof fetch = async (input, init) => {
					const path = new URL(String(input)).pathname;
					const local = 'http://127.0.0.1:' + address.port;
					expect(String(input)).toBe(origin + '/operations');
					const body = String(init?.body);
					const swapped = body.startsWith('v1/') ? 'v2/' : 'v1/';
					expect(
						(await fetch(local + path, { ...init, body: swapped + body.slice(3) })).status
					).toBe(401);
					return fetch(local + path, init);
				};
				const wrong = remoteProvisioner(origin, key, http, !labelSessions);
				await expect(wrong.add(domain)).rejects.toMatchObject({ status: 503 });
				await expect(wrong.remove(domain)).rejects.toMatchObject({ status: 503 });
				expect(provider).not.toHaveBeenCalled();
				if (labelSessions) {
					const client = remoteProvisioner(origin, key, http, true);
					await client.add(domain);
					await client.remove(domain);
					expect(provider.mock.calls.map(([url]) => url)).toEqual(
						Array(3).fill('https://api.netlify.com/api/v1/sites/site')
					);
				}
			} finally {
				server.close();
			}
		}
	);
	it('restricts a signed operation to one domain and rejects tampering and replay', async () => {
		const aliases = ['erms.example.com'];
		const provider = vi.fn(async (input: string, init: RequestInit) => {
			const netlify = input === 'https://api.netlify.com/api/v1/sites/site';
			if (!netlify) expect(input).toBe('https://api.supabase.com/v1/projects/project/config/auth');
			expect(init.redirect).toBe('error');
			expect(new Headers(init.headers).get('authorization')).toBe(
				'Bearer ' + (netlify ? config.netlifyToken : config.supabaseToken)
			);
			if (netlify && init.body)
				aliases.splice(0, aliases.length, ...JSON.parse(String(init.body)).domain_aliases);
			return Response.json(
				netlify ? { domain_aliases: aliases } : { uri_allow_list: '', private: 'sensitive' }
			);
		});
		const server = domainServer(key, { ...config, fetch: provider as unknown as typeof fetch });
		server.listen(0, '127.0.0.1');
		await once(server, 'listening');
		try {
			const address = server.address();
			if (!address || typeof address === 'string') throw new Error('Expected TCP');
			const local = 'http://127.0.0.1:' + address.port;
			const client = remoteProvisioner(origin, key, async (input, init) => {
				expect(init?.redirect).toBe('error');
				expect(JSON.stringify(init)).not.toContain('fake-');
				const url = local + new URL(String(input)).pathname;
				expect((await fetch(url, { method: 'POST' })).status).toBe(401);
				expect((await fetch(url + 'x', init)).status).toBe(401);
				expect(String(input)).toBe(origin + '/operations');
				const body = String(init?.body);
				for (const changed of [
					body.replace(domain, 'other.example.com'),
					body.replace(/add|remove/, (a) => (a === 'add' ? 'remove' : 'add'))
				]) {
					expect((await fetch(url, { ...init, body: changed })).status).toBe(401);
				}
				expect((await fetch(url, { ...init, body: 'x'.repeat(264) })).status).toBe(413);
				const response = await fetch(url, init);
				expect((await fetch(url, init)).status).toBe(401);
				expect(await response.clone().text()).toBe('');
				return response;
			});
			await client.add(domain);
			expect(aliases).toEqual(['erms.example.com', domain]);
			await client.remove(domain);
			expect(aliases).toEqual(['erms.example.com']);
			expect(provider).toHaveBeenCalledTimes(7);
		} finally {
			server.close();
		}
	});

	it('limits requests across spoofed client addresses and refills the bucket', async () => {
		const provider = vi.fn();
		const clock = vi.spyOn(performance, 'now').mockReturnValue(0);
		const server = domainServer(key, { ...config, fetch: provider });
		server.listen(0, '127.0.0.1');
		await once(server, 'listening');
		try {
			const address = server.address();
			if (!address || typeof address === 'string') throw new Error('Expected TCP');
			const send = (i: number) =>
				fetch('http://127.0.0.1:' + address.port + '/operations', {
					method: 'POST',
					headers: { 'x-forwarded-for': '192.0.2.' + i }
				});
			for (let i = 0; i < 60; i++) expect((await send(i)).status).toBe(401);
			const limited = await send(60);
			expect(limited.status).toBe(429);
			expect(limited.headers.get('retry-after')).toBe('1');
			clock.mockReturnValue(1000);
			expect((await send(61)).status).toBe(401);
			expect((await send(62)).status).toBe(429);
			expect(provider).not.toHaveBeenCalled();
		} finally {
			clock.mockRestore();
			server.close();
		}
	});
	it('surfaces throttling as retryable', async () => {
		await expect(
			remoteProvisioner(origin, key, async () => new Response(null, { status: 429 })).remove(domain)
		).rejects.toMatchObject({ status: 503 });
	});
});
