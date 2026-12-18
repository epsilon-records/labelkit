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
			orgId: 'a',
			orgName: 'Epsilon Records',
			name: 'Epsilon Records',
			iconMin: 32,
			iconMax: 512,
			domain: { retired: [] }
		},
		form: null
	} as unknown as PageProps);
	const preview = screen.getByRole('region', { name: 'Portal preview' });
	const name = screen.getByLabelText('Display name');
	await fireEvent.input(name, { target: { value: 'ERMS' } });
	await fireEvent.input(screen.getByLabelText('Accent colour'), { target: { value: '#112233' } });
	expect(preview.textContent).toContain('ERMS');
	expect(getComputedStyle(screen.getByText('Preview')).color).toBe('rgb(255, 255, 255)');
	await fireEvent.input(name, { target: { value: 'W'.repeat(60) } });
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
	await fireEvent.click(screen.getByText('Reset to defaults'));
	expect(preview.textContent).toContain('LabelKit');
	expect(new FormData((name as HTMLInputElement).form!).get('displayName')).toBe('');
});
