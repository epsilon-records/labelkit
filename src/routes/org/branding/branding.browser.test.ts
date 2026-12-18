import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import '../../../app.css';
import '../../../tailwind.css';
import Branding from './+page.svelte';
import type { PageProps } from './$types';

vi.mock('$app/state', () => ({ page: { data: {} } }));
afterEach(cleanup);

it.each([320, 1280])('previews edits and stages a reset at %i px', async (width) => {
	await page.viewport(width, 1050);
	render(Branding, {
		data: {
			onboarding: true,
			orgId: 'a',
			orgName: 'Epsilon Records',
			name: 'Epsilon Records',
			iconMin: 32,
			iconMax: 512,
			domain: { retired: [] }
		},
		form: null
	} as unknown as PageProps);
	const next = screen.getByRole('button', { name: 'Continue to import' }) as HTMLButtonElement;
	expect(next.form?.getAttribute('action')).toBe('/onboarding');
	expect(new FormData(next.form!, next).get('orgId')).toBe('a');
	const preview = screen.getByRole('region', { name: 'Portal preview' });
	const input = screen.getByLabelText('Portal logo and tab icon') as HTMLInputElement;
	const canvas = document.createElement('canvas');
	canvas.width = canvas.height = 32;
	const png = await new Promise<Blob>((resolve) => canvas.toBlob((blob) => resolve(blob!)));
	const upload = new DataTransfer();
	upload.items.add(new File([png], 'logo.png', { type: 'image/png' }));
	input.files = upload.files;
	await fireEvent.change(input);
	await expect.poll(() => preview.querySelector('img')?.naturalWidth).toBe(32);
	const name = screen.getByLabelText('Display name');
	await fireEvent.input(name, { target: { value: 'ERMS' } });
	await fireEvent.input(screen.getByLabelText('Accent colour'), { target: { value: '#112233' } });
	expect(preview.textContent).toContain('ERMS');
	expect(getComputedStyle(screen.getByText('Preview')).color).toBe('rgb(255, 255, 255)');
	await fireEvent.input(name, { target: { value: 'W'.repeat(60) } });
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
	await fireEvent.click(screen.getByText('Reset to defaults'));
	expect(input.files?.length).toBe(0);
	expect(preview.querySelector('img')).toBeNull();
	expect(preview.textContent).toContain('LabelKit');
	expect(new FormData((name as HTMLInputElement).form!).get('displayName')).toBe('');
});

it('keeps the sender preview separate from portal provisioning', () => {
	render(Branding, {
		data: { orgId: 'active', domain: { retired: [] } },
		form: { senderPreview: 'auth.example.com' }
	} as unknown as PageProps);
	const section = screen.getByRole('region', { name: 'Sign-in sender preview' });
	expect(section.textContent).toContain('doesn’t verify the domain, activate a sender');
	const input = screen.getByLabelText('Sender domain') as HTMLInputElement;
	expect(input.form?.getAttribute('action')).toBe('?/previewSender');
	expect(new FormData(input.form!).get('orgId')).toBe('active');
	expect(screen.getByText('Preview only · no-reply@auth.example.com')).toBeTruthy();
});

it('shows only DNS instructions and submits the current revision for activation', () => {
	render(Branding, {
		data: {
			orgId: 'active',
			domain: { retired: [] },
			senderSetup: {
				pending: 'auth.example.com',
				phase: 'dns',
				challenge: 'nonce',
				revision: 'current',
				records: [{ name: 'send', type: 'MX', priority: 10, value: 'mx.example.com' }]
			}
		},
		form: null
	} as unknown as PageProps);
	expect(screen.getByText('labelkit-sender=nonce')).toBeTruthy();
	expect(screen.getByText('mx.example.com')).toBeTruthy();
	const submit = screen.getByRole('button', { name: 'Verify and activate' }) as HTMLButtonElement;
	expect(submit.form?.getAttribute('action')).toBe('?/changeSender');
	expect(Object.fromEntries(new FormData(submit.form!, submit))).toEqual({
		operation: 'check',
		orgId: 'active',
		revision: 'current'
	});
});
