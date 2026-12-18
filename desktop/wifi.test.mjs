// Run with node --test desktop/wifi.test.mjs after installing Playwright Chromium.
import { chromium } from 'playwright';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

test('phone review is self-contained and requires explicit agreement', async () => {
	const html = await readFile(new URL('./src-tauri/src/wifi/phone.html', import.meta.url), 'utf8');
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

test('only an owner checking the signer, code and exact sheet can confirm', async () => {
	const { build } = await import('vite');
	const { fileURLToPath } = await import('node:url');
	const root = fileURLToPath(new URL('.', import.meta.url));
	const entry = root + 'wifi-fixture.js';
	const result = await build({
		root,
		logLevel: 'error',
		plugins: [
			{
				name: 'isolated-owner-view',
				resolveId(id) {
					if (id === entry) return id;
				},
				load(id) {
					if (id === entry)
						return `import {mount} from 'svelte';
        import Sheet from './src/lib/SplitSheet.svelte';
        mount(Sheet,{target:document.body,props:{label:'a',release:'b'}});`;
				}
			}
		],
		build: { write: false, lib: { entry, name: 'SheetTest', formats: ['iife'] } }
	});
	const script = [result]
		.flat()
		.flatMap((r) => r.output)
		.find((o) => o.type === 'chunk').code;
	const browser = await chromium.launch();
	try {
		const page = await browser.newPage();
		await page.route('**/*', (route) => route.abort());
		await page.evaluate(() => {
			window.calls = [];
			window.__TAURI_INTERNALS__ = {
				invoke: async (cmd, args) => {
					window.calls.push({ cmd, args });
					if (cmd === 'sheet_view')
						return {
							sheet: {
								title: 'Title',
								label: 'Label',
								upc: '036000291452',
								shares: [{ payee_id: 'p', payee: 'Signer', share_ppm: 450000 }],
								remainder: 550000,
								consent: 'I agree.'
							},
							digest: 'terms',
							history: [],
							addresses: ['192.168.1.3']
						};
					if (cmd === 'sheet_open') return { id: 'invite', svg: '<svg/>' };
					if (cmd === 'sheet_ping')
						return {
							code: '52AF897C',
							name: 'Signer',
							digest: window.changed ? 'changed' : 'terms'
						};
				}
			};
		});
		await page.addScriptTag({ content: script });
		const click = (name) => page.getByRole('button', { name }).click();
		const open = () => click(/Open Wi-Fi invitation/);
		const confirm = page.getByRole('button', { name: /Confirm and save/ });
		await click('Review split sheet');
		await page.getByText(/HTTP is unencrypted/).waitFor();
		await open();
		await page.getByText(/52AF897C/).waitFor();
		assert.equal(await confirm.isDisabled(), true);
		await click('Reject submission');
		await page.getByText(/Submission rejected/).waitFor();
		assert.equal(
			await page.evaluate(() => window.calls.some((c) => c.cmd === 'sheet_close')),
			true
		);
		await page.evaluate(() => (window.changed = true));
		await open();
		await page.getByText(/did not match/).waitFor();
		assert.equal(
			await page.evaluate(() => window.calls.some((c) => c.cmd === 'sheet_confirm')),
			false
		);
		await page.evaluate(() => (window.changed = false));
		await click('Review split sheet');
		await open();
		await page.getByRole('checkbox').check();
		await confirm.click();
		await page.getByText(/Signature confirmed/).waitFor();
		assert.deepEqual(
			await page.evaluate(() =>
				window.calls.filter((c) => c.cmd === 'sheet_confirm').map((c) => c.args)
			),
			[{ id: 'invite', digest: 'terms', code: '52AF897C', verified: true }]
		);
	} finally {
		await browser.close();
	}
});
