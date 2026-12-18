import { test, expect } from '@playwright/test';

test('public reference stays readable with no signed-in runner', async ({ page, request }) => {
	await page.goto('/docs');
	await page.waitForLoadState('networkidle');
	await expect(page.getByRole('button', { name: /^Run / })).toHaveCount(0);
	await expect(page.getByText('JavaScript', { exact: true })).toHaveCount(8);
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
