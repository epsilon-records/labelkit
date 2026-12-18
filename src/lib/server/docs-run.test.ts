import { it, expect, vi } from 'vitest';
import { POST } from '../../routes/docs/run/+server';

const url = new URL('https://localhost/docs/run');
const userId = 'member',
	orgId = 'active';
const db = vi.fn();
const locals = {
	user: { id: userId },
	membership: { orgId, onboardedAt: new Date(), role: 'viewer' },
	db
};
async function run(read: unknown, overrides: object = {}, origin = url.origin) {
	const request = new Request(url, {
		method: 'POST',
		headers: { origin, 'content-type': 'application/json' },
		body: JSON.stringify({ userId, orgId, read })
	});
	const response = await POST({ request, url, locals: { ...locals, ...overrides } } as never);
	expect(response.headers.get('cache-control')).toContain('no-store');
	expect(db).not.toHaveBeenCalled();
	return response.status;
}

it('rejects anonymous, key, closed, missing, switched and cross-origin sessions before querying', async () => {
	const read = { operation: 'listArtists' };
	expect(await run(read, { user: null })).toBe(401);
	expect(await run(read, { apiKey: {} })).toBe(401);
	expect(await run(read, { membership: null })).toBe(401);
	expect(await run(read, { membership: { ...locals.membership, closedAt: new Date() } })).toBe(401);
	expect(await run(read, { user: { id: 'another' } })).toBe(409);
	expect(await run(read, { membership: { ...locals.membership, orgId: 'other' } })).toBe(409);
	expect(await run(read, {}, 'https://other.invalid')).toBe(403);
});
it('rejects creates, arbitrary URLs and parameter smuggling', async () => {
	for (const operation of [
		'createArtist',
		'createRecording',
		'createRelease',
		'addTrack',
		'https://other.invalid',
		'getOpenapi',
		'__proto__'
	])
		expect(await run({ operation })).toBe(400);
	expect(await run({ operation: 'listArtists', url: 'https://other.invalid' })).toBe(400);
	expect(await run({ operation: 'getRelease', id: 'id', method: 'POST' })).toBe(400);
});
