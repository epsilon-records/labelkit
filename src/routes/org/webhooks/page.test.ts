import { render } from 'svelte/server';
import { expect, it, vi } from 'vitest';
import Webhooks from './+page.svelte';
import { actions, load } from './+page.server';

it('keeps webhook history and actions owner-only and refuses stale label forms', async () => {
	const db = vi.fn();
	const request = new Request('https://example.test/org/webhooks', {
		method: 'POST',
		body: new URLSearchParams({ org: 'other', operation: 'test' })
	});
	const event = (role: string) =>
		({
			request,
			locals: { membership: { role, orgId: 'here' }, db },
			setHeaders: vi.fn()
		}) as never;
	for (const role of ['agent', 'catalog_manager', 'rights_admin', 'viewer']) {
		await expect(load(event(role))).rejects.toMatchObject({ status: 403 });
		await expect(actions.default(event(role))).rejects.toMatchObject({ status: 403 });
	}
	expect(await actions.default(event('owner'))).toMatchObject({ status: 403 });
	expect(db).not.toHaveBeenCalled();
});
it('shows only explicit test controls on active subscriptions and distinguishes failed deliveries', () => {
	const subscription = {
		id: 'sub',
		endpoint: 'https://example.test/',
		enabled: true,
		revision: 'rev',
		events: ['release.created']
	};
	const data = {
		orgId: 'org',
		orgName: 'Test',
		subscriptions: [subscription, { ...subscription, id: 'disabled', enabled: false }],
		events: subscription.events,
		history: [
			{
				id: 'one',
				subscription_id: 'sub',
				event_type: 'webhook.test',
				attempts: 12,
				state: 'failed',
				status_code: 503,
				created_at: new Date('2026-03-22T13:15:00Z')
			}
		]
	};
	const html = render(Webhooks, { props: { data, form: null } as never }).body;
	expect(html.match(/Send test event/g)).toHaveLength(1);
	expect(html).toContain('HTTP 503');
	expect(html).toContain('13:15:00');
	expect(html).toContain('failed');
	expect(html).toContain('webhook.test');
	expect(html).not.toContain('signing secret now');
});
