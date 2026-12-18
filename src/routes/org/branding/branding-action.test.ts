import { expect, it, vi } from 'vitest';
import { actions } from './+page.server';

vi.mock('#lib/server/custom-domain-env.js', () => ({ domainProvisioner: vi.fn() }));

function submit(role: string, orgId: string) {
	const db = vi.fn();
	const request = new Request('https://labelkit.co/org/branding?/save', {
		method: 'POST',
		body: new URLSearchParams({ orgId, displayName: 'ERMS' })
	});
	const locals = { membership: { role, orgId: 'active' }, db };
	return { db, result: actions.save({ request, locals } as never) };
}

it('refuses a stale form after an owner switches labels', async () => {
	const { db, result } = submit('owner', 'previous');
	await expect(result).resolves.toMatchObject({ status: 409 });
	expect(db).not.toHaveBeenCalled();
});

it('refuses a viewer before writing branding', async () => {
	const { db, result } = submit('viewer', 'active');
	await expect(result).rejects.toMatchObject({ status: 403 });
	expect(db).not.toHaveBeenCalled();
});
