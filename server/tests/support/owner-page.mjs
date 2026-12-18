import { chromium } from '@playwright/test';
import { createInterface } from 'node:readline';
import assert from 'node:assert/strict';

const browser = await chromium.launch();
try {
	const page = await browser.newPage({ viewport: { width: 375, height: 812 } });
	let step = 0;
	for await (const line of createInterface({ input: process.stdin })) {
		await page.setContent(JSON.parse(line));
		const content = await page.locator('main').innerText();
		assert.match(content, /Test only/);
		assert.equal(
			await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
			true
		);
		if (step === 3) {
			assert.match(content, /Test queued/);
			break;
		}
		assert.match(content, /Disc 1 · Track 1/);
		assert.match(content, /SHA-256/);
		assert.match(content, /Desktop owner 50000000-/);
		const form = page.locator('form');
		assert.equal(await form.evaluate((f) => f.checkValidity()), false);
		if (step === 0) {
			await page.getByRole('radio', { name: /Verified PNG/ }).check();
			assert.equal(await form.evaluate((f) => f.checkValidity()), false);
			await page.getByRole('radio', { name: /Verified WAV .*Desktop/ }).check();
		} else {
			assert.match(content, step === 1 ? /Review version 4/ : /Approved version 4/);
			await page.getByRole('checkbox').check();
		}
		await form.evaluate(
			(f) =>
				(f.onsubmit = (e) => {
					e.preventDefault();
					window.fields = Array.from(new FormData(f));
				})
		);
		await page.getByRole('button').click();
		console.log(JSON.stringify(await page.evaluate(() => window.fields)));
		step++;
	}
	assert.equal(step, 3);
} finally {
	process.stdin.pause();
	await browser.close();
}
