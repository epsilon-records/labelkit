// Run with the desktop dev server on port 5174. All Tauri calls stay in this page.
import assert from 'node:assert/strict';
import { chromium } from 'playwright';
const browser = await chromium.launch({ args: ['--disable-gpu', '--audio-buffer-size=4096'] });
try {
	const page = await browser.newPage();
	page.on('pageerror', console.error);
	await page.route('http://localhost:5174/', (route) =>
		route.fulfill({ contentType: 'text/html', body: '<main></main>' })
	);
	await page.goto('http://localhost:5174/');
	await page.evaluate(async () => {
		const { mount } = await import('/node_modules/.vite/deps/svelte.js');
		const { default: Campaign } = await import('/src/lib/Campaign.svelte');
		const label = { name: 'Test', org_id: 'org' };
		const release = {
			id: 'a',
			title: 'Tone',
			display_artist_name: 'Test artist',
			release_date: '2030-01-02',
			label: 'Test',
			upc: '001'
		};
		const canvas = document.createElement('canvas');
		canvas.width = canvas.height = 100;
		canvas.getContext('2d').fillRect(0, 0, 100, 100);
		const artwork = await (await new Promise((resolve) => canvas.toBlob(resolve))).arrayBuffer();
		const master = new ArrayBuffer(44 + 16000 * 20);
		const wav = new DataView(master);
		const text = (offset, value) =>
			new Uint8Array(master).set(new TextEncoder().encode(value), offset);
		text(0, 'RIFF');
		wav.setUint32(4, master.byteLength - 8, true);
		text(8, 'WAVEfmt ');
		wav.setUint32(16, 16, true);
		wav.setUint16(20, 1, true);
		wav.setUint16(22, 1, true);
		wav.setUint32(24, 8000, true);
		wav.setUint32(28, 16000, true);
		wav.setUint16(32, 2, true);
		wav.setUint16(34, 16, true);
		text(36, 'data');
		wav.setUint32(40, master.byteLength - 44, true);
		for (let i = 0; i < 160000; i++)
			wav.setInt16(44 + 2 * i, 12000 * Math.sin((i * Math.PI) / 10), true);
		const files = { master, artwork };
		const assets = await Promise.all(
			Object.entries(files).map(async ([kind, bytes]) => ({
				kind,
				id: kind,
				sha256: Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), (n) =>
					n.toString(16).padStart(2, '0')
				).join('')
			}))
		);
		window.calls = [];
		window.__TAURI_INTERNALS__ = {
			invoke: async (cmd, args, options) => {
				if (cmd === 'release_detail') return { release, label, assets, tracks: [] };
				if (cmd === 'campaign_asset') return files[args.asset].slice(0);
				if (cmd === 'campaign_upload') {
					window.calls.push([cmd, options.headers['x-org'], new Uint8Array(args)[0]]);
					return 'org/file.jpg';
				}
				if (cmd === 'promote_save') {
					window.calls.push([cmd, args.draft]);
					return 'draft';
				}
				throw Error(cmd);
			}
		};
		mount(Campaign, {
			target: document.querySelector('main'),
			props: {
				label,
				releases: [release, { ...release, id: 'b', label: 'Other' }],
				accounts: [{ connected: true, platform: 'instagram', id: 'ig', handle: 'mock' }],
				refresh: async () => {}
			}
		});
	});
	await page.locator('summary').click();
	assert.equal(await page.locator('option').count(), 2);
	await page.getByLabel('Release').selectOption('a');
	await page.getByLabel('Length').fill('15');
	await page.getByLabel('AudioKit').setInputFiles({
		name: 'analysis.json',
		mimeType: 'application/json',
		buffer: Buffer.from(
			JSON.stringify({
				points: 20,
				peaks: Array(5).fill(0).concat(Array(15).fill(1)),
				sample_rate: 8000,
				channels: 1,
				duration_seconds: 20
			})
		)
	});
	await page.getByText('Make previews').click();
	await page.locator('video,[role=alert]').first().waitFor({ timeout: 45000 });
	assert.equal(
		await page
			.locator('[role=alert]')
			.textContent({ timeout: 1000 })
			.catch(() => null),
		null
	);
	assert.match(await page.locator('.preview').innerText(), /15 s from 5.0 s/);
	assert.deepEqual(
		await page.locator('video').evaluate((v) => [v.videoWidth, v.videoHeight]),
		[720, 1280]
	);
	assert.deepEqual(
		await page.locator('img').evaluate((v) => [v.naturalWidth, v.naturalHeight]),
		[1080, 1080]
	);
	assert.deepEqual(
		await page.locator('input[type=date]').evaluateAll((inputs) => inputs.map((i) => i.value)),
		['2029-12-26', '2030-01-02', '2030-01-09']
	);
	assert.deepEqual(await page.evaluate(() => window.calls), []);
	await page.getByLabel('Destination').selectOption('ig');
	await page.getByLabel('Use square still').first().check();
	await page.getByLabel('Proposed caption').first().fill('Edited');
	await page.getByText('Save draft').first().click();
	await page.getByText('Draft saved.', { exact: false }).waitFor();
	const calls = await page.evaluate(() => window.calls);
	assert.equal(calls.length, 2);
	assert.deepEqual(calls[0], ['campaign_upload', 'org', 255]);
	assert.equal(calls[1][0], 'promote_save');
	assert.equal(calls[1][1].caption, 'Edited\n\n#Test #Testartist');
	assert.equal(calls[1][1].kind, 'image');
	assert.equal(await page.getByText('Save draft').count(), 2);
	console.log('Offline campaign passed.');
	const ui = await browser.newPage();
	ui.on('pageerror', console.error);
	await ui.route('http://localhost:5174/', (route) =>
		route.fulfill({ contentType: 'text/html', body: '<main></main>' })
	);
	await ui.goto('http://localhost:5174/');
	await ui.evaluate(async () => {
		const { mount } = await import('/node_modules/.vite/deps/svelte.js');
		const { default: View } = await import('/src/lib/PromoteView.svelte');
		window.results = [];
		window.__TAURI_INTERNALS__ = {
			invoke: async (cmd, args) => {
				if (cmd === 'promote_labels') return [{ name: 'Test', org_id: 'org', role: 'owner' }];
				if (cmd === 'promote_state')
					return {
						accounts: [{ id: 'one', connected: true, platform: 'instagram', handle: 'mock' }],
						posts: [1, 2].map((n) => ({
							id: 'draft' + n,
							account_id: 'one',
							kind: 'reel',
							status: 'draft',
							updated_at: '2026-01-01T10:00:00.123456Z',
							scheduled_at: '2030-01-01T10:00:00Z',
							caption: 'caption ' + n
						}))
					};
				if (cmd === 'list_releases') return [];
				window.results.push([cmd, args]);
				if (cmd === 'plugin:dialog|message') return window.accept ? 'Approve' : 'Not yet';
				if (cmd === 'promote_approve') return;
				throw Error(cmd);
			}
		};
		mount(View, {
			target: document.querySelector('main'),
			props: { onerror: console.error, onok: () => {} }
		});
	});
	const buttons = ui.getByRole('button', { name: 'Approve', exact: true });
	await buttons.first().click();
	assert.deepEqual(await ui.evaluate(() => window.results.map((x) => x[0])), [
		'plugin:dialog|message'
	]);
	await ui.evaluate(() => (window.accept = true));
	await buttons.nth(1).click();
	await ui.waitForFunction(() => window.results.length === 3);
	const actions = await ui.evaluate(() => window.results);
	assert.deepEqual(actions[2], [
		'promote_approve',
		{ id: 'draft2', updatedAt: '2026-01-01T10:00:00.123456Z' }
	]);
	console.log('Cancel and explicit per-post approval passed.');
} finally {
	await browser.close();
}
