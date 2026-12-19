// Run with node --test desktop/wifi.test.mjs after installing Playwright Chromium.
import { chromium } from 'playwright';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

test('phone review is self-contained and requires explicit agreement', async () => {
	const html = await readFile(new URL('./native/src/wifi/phone.html', import.meta.url), 'utf8');
	const browser = await chromium.launch();
	try {
		for (const width of [320, 390, 430]) {
			const page = await browser.newPage({ viewport: { width, height: 780 }, isMobile: true });
			const requests = [];
			const payee = 'Signer <img src="/external">';
			const digest = 'a'.repeat(64);
			const url = 'http://127.0.0.1:53129/';
			await page.route('**/*', async (route) => {
				const req = route.request();
				requests.push(req.url());
				if (req.url() !== url) return route.abort();
				if (req.method() === 'GET')
					return route.fulfill({
						contentType: 'text/html',
						headers: { 'Referrer-Policy': 'same-origin' },
						body: html
					});
				if ((await req.headerValue('origin')) !== new URL(url).origin) return route.abort();
				const data = req.postDataJSON();
				if (data.action === 'Review')
					return route.fulfill({
						json: {
							digest,
							payee,
							sheet: {
								label: 'Label',
								title: 'Title',
								upc: '036000291452',
								shares: [{ payee, share_ppm: 999999 }],
								remainder: 1,
								consent: 'I agree.'
							}
						}
					});
				return route.fulfill({ json: { code: '52AF897C' } });
			});
			await page.goto(url + '#secret');
			const button = page.getByRole('button');
			await button.waitFor({ timeout: 5000 });
			assert.equal(page.url(), url);
			assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
			assert.deepEqual(await page.locator('dd').allTextContents(), ['99,9999%', '0,0001%', '100%']);
			assert.equal(await button.isDisabled(), true);
			await page.getByRole('textbox').fill(payee);
			assert.equal(await button.isDisabled(), true);
			await page.getByRole('checkbox').check();
			const submission = page.waitForRequest((r) => r.method() === 'POST');
			await button.click();
			assert.deepEqual((await submission).postDataJSON(), {
				action: 'Sign',
				token: 'secret',
				name: payee,
				consent: true,
				digest
			});
			await page.getByText(/Pending owner confirmation · 52AF897C/).waitFor();
			assert.deepEqual(requests, [url, url, url]);
			await page.close();
		}
	} finally {
		await browser.close();
	}
});
