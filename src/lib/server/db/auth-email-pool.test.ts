import { expect, it, vi } from 'vitest';
import { authEmailRunner, db } from './client';

const pools = vi.hoisted(() => ({
	catalogue: {
		transaction: vi.fn(() => {
			throw new Error('catalogue pool exhausted');
		})
	},
	hook: { transaction: vi.fn(async (run) => run({ execute: vi.fn() })) }
}));
vi.mock('./index', () => ({
	createDb: (_url: string, options?: { max: number }) =>
		options?.max === 2 ? pools.hook : pools.catalogue
}));

it('the Send Email hook can run while invitations occupy the catalogue pool', async () => {
	expect(db()).toBe(pools.catalogue);
	await expect(
		authEmailRunner()(async (tx) => {
			expect(tx.execute).toHaveBeenCalledOnce();
			return 'ran';
		})
	).resolves.toBe('ran');
	expect(pools.hook.transaction).toHaveBeenCalledOnce();
	expect(pools.catalogue.transaction).not.toHaveBeenCalled();
});
