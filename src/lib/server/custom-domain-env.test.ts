import { expect, it, vi } from 'vitest';
import { domainProvisioner } from './custom-domain-env.js';

const env = vi.hoisted(() => ({
	LABEL_SESSIONS: false,
	DOMAIN_SERVICE_ORIGIN: '',
	DOMAIN_SERVICE_KEY: '',
	NETLIFY_API_TOKEN: 'fake',
	NETLIFY_SITE_ID: 'site',
	SUPABASE_ACCESS_TOKEN: 'fake',
	SUPABASE_PROJECT_REF: 'project'
}));
vi.mock('$app/env/private', () => env);

it('keeps existing sites working but never falls back once cutover starts', async () => {
	expect(domainProvisioner().configured).toBe(true);
	env.DOMAIN_SERVICE_ORIGIN = 'https://service.example';
	expect(domainProvisioner().configured).toBe(false);
	env.DOMAIN_SERVICE_ORIGIN = '';
	env.DOMAIN_SERVICE_KEY = 'a'.repeat(64);
	expect(domainProvisioner().configured).toBe(false);
	env.DOMAIN_SERVICE_ORIGIN = 'https://service.example';
	const http = vi.fn().mockRejectedValue(new Error('offline'));
	vi.stubGlobal('fetch', http);
	try {
		await expect(domainProvisioner().add('tenant.example.com')).rejects.toMatchObject({
			status: 502
		});
		expect(http).toHaveBeenCalledTimes(1);
		expect(http.mock.calls[0][0]).toBe('https://service.example/operations');
		expect(http.mock.calls[0][1].body).toBe('v1/add/tenant.example.com');
	} finally {
		vi.unstubAllGlobals();
	}
});

it('uses the same session flag for local credentials and the signed service body', async () => {
	const saved = { ...env };
	const http = vi.fn().mockResolvedValue(Response.json({ domain_aliases: ['tenant.example.com'] }));
	vi.stubGlobal('fetch', http);
	try {
		Object.assign(env, {
			DOMAIN_SERVICE_ORIGIN: '',
			DOMAIN_SERVICE_KEY: '',
			SUPABASE_ACCESS_TOKEN: '',
			LABEL_SESSIONS: true
		});
		await domainProvisioner().add('tenant.example.com');
		expect(http).toHaveBeenCalledTimes(1);
		env.DOMAIN_SERVICE_ORIGIN = 'https://service.example';
		env.DOMAIN_SERVICE_KEY = 'a'.repeat(64);
		http.mockResolvedValue(new Response(null, { status: 400 }));
		await expect(domainProvisioner().add('tenant.example.com')).rejects.toMatchObject({
			status: 502
		});
		expect(http).toHaveBeenCalledTimes(2);
		expect(http.mock.calls[1][0]).toBe('https://service.example/operations');
		expect(http.mock.calls[1][1].body).toBe('v2/add/tenant.example.com');
	} finally {
		Object.assign(env, saved);
		vi.unstubAllGlobals();
	}
});
