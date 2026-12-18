import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import '../../app.css';
import '../../tailwind.css';
import Welcome from './+page.svelte';
import type { PageProps } from './$types';

vi.mock('$app/state', () => ({ page: { data: {} } }));
afterEach(cleanup);

function welcome(role: string) {
	render(Welcome, {
		data: { role, orgName: 'W'.repeat(120), orgId: 'active' },
		form: null
	} as unknown as PageProps);
}
it.each([320, 1280])('offers branding and a scoped import at %i px', async (width) => {
	await page.viewport(width, 900);
	welcome('owner');
	expect(screen.getByRole('link', { name: 'Review branding' }).getAttribute('href')).toBe(
		'/org/branding'
	);
	const button = screen.getByRole('button', { name: 'Go straight to import' }) as HTMLButtonElement;
	const form = new FormData(button.form!, button);
	expect(form.get('orgId')).toBe('active');
	expect(form.get('next')).toBe('import');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
});
it('keeps owner controls out of member onboarding', () => {
	welcome('viewer');
	expect(screen.queryByRole('link')).toBeNull();
	expect(screen.getAllByRole('button')).toHaveLength(1);
});
