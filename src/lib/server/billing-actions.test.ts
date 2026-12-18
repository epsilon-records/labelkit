import { afterEach, expect, it, vi } from 'vitest';
import { actions } from '../../routes/org/billing/+page.server';
import * as plansEnv from './plans-env';

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

function eventFor(orgId: string, role = 'owner') {
	const url = new URL('https://labelkit.co/org/billing?orgId=other');
	return {
		locals: { membership: { role, orgId, orgName: orgId } },
		url,
		request: new Request(url, {
			method: 'POST',
			body: new URLSearchParams({ orgId: 'other', interval: 'year' })
		})
	} as Parameters<typeof actions.upgrade>[0];
}

function enableBilling() {
	vi.spyOn(plansEnv, 'plansConfig').mockReturnValue({
		enabled: true,
		billingUrl: 'https://billing.example',
		adminToken: 'test',
		exemptOrgIds: []
	});
}

const destinations = {
	checkout: 'https://checkout.stripe.com/c/pay/test',
	portal: 'https://billing.stripe.com/p/session/test'
};

it('routes checkout and portal by active owner membership despite submitted label IDs', async () => {
	enableBilling();
	const billing = vi.fn(async (url: string) => {
		const action = url.endsWith('/checkout') ? 'checkout' : 'portal';
		return Response.json({ [action]: { url: destinations[action] } });
	});
	vi.stubGlobal('fetch', billing);
	for (const org of ['org-a', 'org-b']) {
		for (const [action, endpoint] of [
			['upgrade', 'checkout'],
			['manage', 'portal']
		] as const) {
			await expect(actions[action](eventFor(org))).rejects.toMatchObject({
				status: 303,
				location: destinations[endpoint]
			});
			expect(billing).toHaveBeenLastCalledWith(
				`https://billing.example/v1/admin/labels/${org}/${endpoint}`,
				expect.objectContaining({ method: 'POST' })
			);
			await expect(actions[action](eventFor(org, 'viewer'))).rejects.toMatchObject({ status: 403 });
		}
	}
	expect(billing).toHaveBeenCalledTimes(4);
});

it('refuses redirects outside the Stripe origin for each action', async () => {
	enableBilling();
	vi.stubGlobal(
		'fetch',
		vi.fn(async () =>
			Response.json({
				checkout: { url: 'https://checkout.stripe.com.example/session' },
				portal: { url: destinations.checkout }
			})
		)
	);
	for (const action of ['upgrade', 'manage'] as const) {
		await expect(actions[action](eventFor('org-a'))).resolves.toMatchObject({ status: 503 });
	}
});
