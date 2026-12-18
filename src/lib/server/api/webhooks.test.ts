import { endpoint } from '../outbound-endpoint';
import { expect, it } from 'vitest';
import { webhookRoute } from './webhooks';
import { expectMatchesSpec } from './openapi-validate';

it('accepts standard HTTPS DNS endpoints without credentials or IP literals', () => {
	expect(endpoint('https://hooks.example.test')).toBe('https://hooks.example.test/');
	for (const url of [
		'http://example.test',
		'https://user@hooks.example.test',
		'https://localhost',
		'https://127.1',
		'https://[::1]',
		'https://2130706433',
		'https://hooks.example.test:8080',
		'https://example.test?token=x',
		'https://example.test#x'
	])
		expect(endpoint(url)).toBeNull();
});
it('refuses existing catalogue credentials before database access', async () => {
	for (const op of ['list', 'create', 'update', 'rotate', 'disable'] as const) {
		const response = await webhookRoute(op)({
			locals: {
				membership: { role: 'agent' },
				apiKey: { scopes: ['catalog:read', 'catalog:write'] }
			}
		} as never);
		expect(response.status).toBe(403);
	}
});
it('keeps secrets off list responses and excludes delete events', () => {
	const subscription = {
		id: crypto.randomUUID(),
		enabled: true,
		endpoint: 'https://example.test/',
		events: ['release.updated']
	};
	const validate = (row: unknown) =>
		expectMatchesSpec('/v1/webhooks', '200', { data: [row], next_cursor: null });
	validate(subscription);
	expect(() => validate({ ...subscription, secret: 'hidden' })).toThrow(/does not match/);
	expect(() => validate({ ...subscription, events: ['artist.deleted'] })).toThrow(/does not match/);
});
