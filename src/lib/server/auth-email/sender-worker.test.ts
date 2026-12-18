import { randomUUID } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { senderProvider } from './sender-worker';

it('requests only exact-domain sending access and never follows admin redirects', async () => {
	const remote = randomUUID(),
		attempt = randomUUID(),
		key = randomUUID();
	const http = vi.fn<typeof fetch>(async () => Response.json({ id: key, token: 'synthetic' }));
	const provider = senderProvider('mock-admin', http);
	await expect(provider.issue(remote, attempt)).resolves.toEqual({ id: key, token: 'synthetic' });
	expect(http).toHaveBeenCalledWith(
		'https://api.resend.com/api-keys',
		expect.objectContaining({ redirect: 'error', method: 'POST' })
	);
	expect(JSON.parse(String(http.mock.calls[0][1]?.body))).toEqual({
		permission: 'sending_access',
		domain_id: remote,
		name: 'lk-auth-' + attempt
	});
	await expect(provider.issue('', attempt)).rejects.toThrow();
	expect(http).toHaveBeenCalledTimes(1);
});

it('refuses sender mismatches and recovers only the exact attempt across pages', async () => {
	const remote = randomUUID(),
		attempt = randomUUID(),
		other = randomUUID(),
		domain = 'auth.example.com';
	const http = vi
		.fn<typeof fetch>()
		.mockResolvedValueOnce(
			Response.json({
				id: remote,
				name: 'example.com',
				status: 'verified',
				capabilities: { sending: 'enabled' },
				records: []
			})
		)
		.mockResolvedValueOnce(
			Response.json({ data: [{ id: other, name: 'lk-auth-' + attempt + 'x' }], has_more: true })
		)
		.mockResolvedValueOnce(
			Response.json({ data: [{ id: remote, name: 'lk-auth-' + attempt }], has_more: false })
		)
		.mockResolvedValueOnce(new Response(null, { status: 404 }));
	const provider = senderProvider('mock-admin', http);
	await expect(provider.inspect(remote, domain)).rejects.toThrow();
	expect(await provider.recover(attempt)).toEqual([remote]);
	expect(http.mock.calls[2][0]).toBe('https://api.resend.com/api-keys?limit=100&after=' + other);
	await provider.revoke(remote);
});
