import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import Inbox from './+page.svelte';
import type { PageProps } from './$types';

vi.mock('$app/state', () => ({ page: { data: {} } }));
afterEach(cleanup);

function show(canDecide: boolean, supported = true) {
	render(Inbox, {
		props: {
			form: null,
			data: {
				orgName: 'Fixture',
				canDecide,
				proposals: [
					{
						id: 'proposal',
						entity: 'release',
						entityId: 'record',
						status: 'pending',
						risk: 'low',
						supported,
						proposedBy: 'assistant',
						proposedByKind: 'agent',
						createdAt: new Date(),
						reason: 'Correction',
						changes: [{ field: 'title', before: 'Original', after: 'Revision' }]
					}
				]
			}
		} as PageProps
	});
}
it('shows origin and a before/after with explicit decisions', () => {
	show(true);
	for (const text of [/an agent .*assistant/, 'Original', 'Revision'])
		expect(screen.getByText(text)).toBeDefined();
	for (const name of ['Accept', 'Reject']) {
		const button = screen.getByRole('button', { name }) as HTMLButtonElement;
		expect(button.form?.method).toBe('post');
		expect(new FormData(button.form!, button).get('id')).toBe('proposal');
		expect(button.value).toBe(name.toLowerCase() + 'ed');
	}
});
it('hides decisions for readers', () => {
	show(false);
	expect(screen.queryByRole('button')).toBeNull();
});
it('only offers rejection for unsupported changes', () => {
	show(true, false);
	expect(screen.getByRole('button').textContent?.trim()).toBe('Reject');
});
