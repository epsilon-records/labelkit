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

it('rejects SVG disguised as an image/png upload before writing', async () => {
	const db = vi.fn();
	const form = new FormData();
	form.set('orgId', 'active');
	form.set('icon', new File(['<svg/>'], 'logo.png', { type: 'image/png' }));
	const request = new Request('https://labelkit.co/org/branding?/save', {
		method: 'POST',
		body: form
	});
	const locals = { membership: { role: 'owner', orgId: 'active' }, db };
	await expect(actions.save({ request, locals } as never)).resolves.toMatchObject({
		status: 400,
		data: { field: 'icon' }
	});
	expect(db).not.toHaveBeenCalled();
});

it('only previews for the current owner and ignores submitted proof and secrets', async () => {
	const db = vi.fn();
	function preview(role: string, orgId: string, senderDomain = 'Auth.Example.com') {
		const request = new Request('https://labelkit.co/org/branding?/previewSender', {
			method: 'POST',
			body: new URLSearchParams({ orgId, senderDomain, verified: 'true', key: 'untrusted' })
		});
		const locals = { membership: { role, orgId: 'active' }, db };
		return actions.previewSender({ request, locals } as never);
	}
	for (const role of ['viewer', 'catalog_manager', 'rights_admin', 'agent']) {
		await expect(preview(role, 'active')).rejects.toMatchObject({ status: 403 });
	}
	await expect(preview('owner', 'other')).resolves.toMatchObject({ status: 409 });
	await expect(preview('owner', 'active', 'auth.labelkit.co')).resolves.toMatchObject({
		status: 400
	});
	await expect(preview('owner', 'active')).resolves.toEqual({ senderPreview: 'auth.example.com' });
	expect(db).not.toHaveBeenCalled();
});

it('refuses sender changes from non-owners and keeps setup disabled by default', async () => {
	const db = vi.fn();
	const attempt = (role: string) =>
		actions.changeSender({ locals: { membership: { role, orgId: 'active' }, db } } as never);
	await expect(attempt('viewer')).rejects.toMatchObject({ status: 403 });
	await expect(attempt('owner')).rejects.toMatchObject({ status: 404 });
	expect(db).not.toHaveBeenCalled();
});
