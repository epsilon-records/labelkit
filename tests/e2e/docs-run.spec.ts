import { readFileSync } from 'node:fs';
import { parse } from 'yaml';
import { test, expect } from '@playwright/test';

const contract = parse(readFileSync('docs/openapi.yaml', 'utf8')) as {
	paths: Record<string, { get?: { operationId: string } }>;
};

test('public reference stays readable with no signed-in runner', async ({ page, request }) => {
	await page.goto('/docs');
	await page.waitForLoadState('networkidle');
	await expect(page.getByRole('button', { name: /^Run / })).toHaveCount(0);
	for (const { get } of Object.values(contract.paths)) {
		if (!get) continue;
		const operation = page.locator('#operation-' + get.operationId);
		await expect(operation.getByText('JavaScript', { exact: true })).toHaveCount(1);
	}
	const probe = await request.get('/docs/run');
	expect(probe.status()).toBe(204);
	expect(probe.headers()['cache-control']).toContain('no-store');
	expect((await request.post('/docs/run', { data: {} })).status()).toBe(401);
});

test('Run discards stale results and fields across label and account changes', async ({ page }) => {
	await page.setViewportSize({ width: 320, height: 700 });
	let orgId = 'A',
		userId = 'first';
	await page.route('**/docs/run', async (route) => {
		const req = route.request();
		if (req.method() === 'GET') return route.fulfill({ json: { userId, orgId, orgName: orgId } });
		const { read } = req.postDataJSON();
		if (read.operation === 'searchCatalog') orgId = 'B';
		if (read.operation === 'listArtists') userId = 'second';
		await route.fulfill({ json: { marker: read.operation } });
	});
	await page.goto('/docs');
	const list = page.locator('#operation-listReleases');
	await expect(page.getByRole('button', { name: /^Run / })).toHaveCount(7);
	await expect(page.locator('#operation-listWebhook')).toBeVisible();
	await expect(page.locator('#operation-listWebhook button')).toHaveCount(0);
	await list.getByRole('button').click();
	await expect(list.getByText(/"marker"/)).toBeVisible();
	expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
	const search = page.locator('#operation-searchCatalog');
	await search.locator('input').fill('q');
	await search.getByRole('button').click();
	await expect(search.getByText('Run with your session · B')).toBeVisible();
	await expect(search.locator('input')).toHaveValue('');
	await expect(page.getByText(/"marker"/)).toHaveCount(0);
	await page.locator('#operation-listArtists button').click();
	await expect(page.locator('#operation-listArtists button')).toBeEnabled();
	await expect(page.getByText(/"marker"/)).toHaveCount(0);
});

test('session failures hide private data and offer retry without a login prompt', async ({
	page
}) => {
	let fail = true;
	await page.route('**/docs/run', async (route) => {
		if (route.request().method() === 'POST') {
			fail = true;
			return route.fulfill({ json: { marker: 'private' } });
		}
		if (fail) return route.fulfill({ status: 503 });
		await route.fulfill({ json: { userId: 'member', orgId: 'active', orgName: 'Active' } });
	});
	await page.goto('/docs');
	const list = page.locator('#operation-listReleases');
	const retry = list.getByRole('button', { name: 'Retry session check' });
	const run = list.getByRole('button', { name: /^Run / });
	await expect(retry).toBeVisible();
	await expect(list.getByText('Log in')).toHaveCount(0);
	fail = false;
	await retry.click();
	await run.click();
	await expect(retry).toBeVisible();
	await expect(list.getByText(/private/)).toHaveCount(0);
	await expect(list.getByText('Log in')).toHaveCount(0);
	fail = false;
	await retry.click();
	await expect(run).toBeVisible();
});
