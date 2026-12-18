import { expect, it, vi } from 'vitest';
import { needsOnboarding } from '#lib/server/org.js';
import { actions } from './+page.server';

const owner = { role: 'owner' as const, orgId: 'active', orgName: 'ERMS', onboardedAt: null };
it('lets only active owners visit branding during setup', () => {
	expect(needsOnboarding(owner, '/org/branding', [])).toBe(false);
	expect(needsOnboarding({ ...owner, role: 'viewer' }, '/org/branding', [])).toBe(true);
	expect(needsOnboarding({ ...owner, closedAt: new Date() }, '/org/branding', [])).toBe(true);
	for (const path of ['/org/branding/other', '/import', '/members'])
		expect(needsOnboarding(owner, path, [])).toBe(true);
});

function submit(role: string, orgId = 'active', next = 'import', onboardedAt: Date | null = null) {
	const db = vi.fn();
	const request = new Request('https://labelkit.co/onboarding', {
		method: 'POST',
		body: new URLSearchParams({ orgId, next })
	});
	const locals = { user: {}, membership: { ...owner, role, onboardedAt }, db };
	return { db, result: actions.default({ locals, request } as never) };
}
it('finishes once and sends the owner to import', async () => {
	const first = submit('owner');
	await expect(first.result).rejects.toMatchObject({ status: 303, location: '/import' });
	expect(first.db).toHaveBeenCalledOnce();
	const again = submit('owner', 'active', 'import', new Date());
	await expect(again.result).rejects.toMatchObject({ location: '/import' });
	expect(again.db).not.toHaveBeenCalled();
});
it('rejects switched labels and forged owner actions before writing', async () => {
	for (const [role, id, status] of [
		['owner', 'previous', 409],
		['viewer', 'active', 403]
	] as const) {
		const { db, result } = submit(role, id);
		await expect(result).rejects.toMatchObject({ status });
		expect(db).not.toHaveBeenCalled();
	}
});
it('keeps ordinary member completion local', async () => {
	await expect(submit('viewer', 'active', 'https://example.org').result).rejects.toMatchObject({
		location: '/'
	});
});
