import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import ThemeSwitch from './ThemeSwitch.svelte';

const root = document.documentElement;

describe('ThemeSwitch', () => {
	beforeEach(() => {
		localStorage.removeItem('theme');
		delete root.dataset.theme;
	});

	afterEach(() => {
		cleanup();
		localStorage.removeItem('theme');
		delete root.dataset.theme;
	});

	it('starts on Light and cycles through Dark, System and back to Light', async () => {
		render(ThemeSwitch);

		const lightName = 'Theme: Light. Switch to Dark';
		const darkName = 'Theme: Dark. Switch to System';
		const systemName = 'Theme: System. Switch to Light';

		// Light is the default: nothing on <html>, nothing stored (shared 0114).
		await fireEvent.click(screen.getByRole('button', { name: lightName }));
		expect(root.dataset.theme).toBe('dark');
		expect(localStorage.getItem('theme')).toBe('dark');

		await fireEvent.click(screen.getByRole('button', { name: darkName }));
		expect(root.dataset.theme).toBe('system');
		expect(localStorage.getItem('theme')).toBe('system');

		await fireEvent.click(screen.getByRole('button', { name: systemName }));
		expect(screen.getByRole('button', { name: lightName })).toBeDefined();
		expect(root.dataset.theme).toBeUndefined();
		expect(localStorage.getItem('theme')).toBeNull();
	});

	it('reads a saved dark preference on mount', async () => {
		localStorage.setItem('theme', 'dark');
		render(ThemeSwitch);

		expect(
			await screen.findByRole('button', { name: 'Theme: Dark. Switch to System' })
		).toBeDefined();
	});
});
