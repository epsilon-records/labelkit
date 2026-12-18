import { expect, it } from 'vitest';
import { createTestDb } from './test-db';

it.each(['existing', 'new'])(
	'resets a full %s bucket that expires while a hit waits for its lock',
	async (bucket) => {
		const { client } = await createTestDb();
		const hit = async () => {
			const [row] =
				await client`SELECT app.hit_rate_limit('busy', 1, interval '24 hours') AS retry`;
			return row.retry;
		};
		if (bucket === 'existing') expect(await hit()).toBe(0);

		let waiting: Promise<number> | undefined;
		let failed = false;
		let result: number | undefined;
		try {
			await client.begin(async (holder) => {
				if (bucket === 'new') {
					await holder`SELECT app.hit_rate_limit('busy', 1, interval '24 hours')`;
				} else {
					await holder`SELECT 1 FROM request_limits WHERE bucket = 'busy' FOR UPDATE`;
				}
				waiting = hit();
				// Stop polling on failure. The original promise rethrows the error after unlock.
				void waiting.catch(() => {
					failed = true;
				});
				// Move expiry between the waiting request's start and lock acquisition.
				// This database is private to the test, so only that hit can be blocked here.
				const blockedOrFailed = async () => {
					const [row] = await holder`
						SELECT EXISTS (
							SELECT FROM pg_locks
							WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
						) AS blocked`;
					return failed || row.blocked;
				};
				await expect.poll(blockedOrFailed, { timeout: 3000 }).toBe(true);
				if (failed) return;
				await holder`
					UPDATE request_limits SET window_start = clock_timestamp() - interval '24 hours'
					WHERE bucket = 'busy'`;
			});
		} finally {
			// Join only after commit or rollback so the waiter can acquire the lock.
			result = await waiting;
		}
		expect(result).toBe(0);
		const [reset] =
			await client`SELECT hits, window_start FROM request_limits WHERE bucket = 'busy'`;
		expect(reset.hits).toBe(1);

		// A full, unexpired window still refuses and counts the hit without sliding.
		const retry = await hit();
		expect(retry).toBeGreaterThan(0);
		expect(retry).toBeLessThanOrEqual(86400);
		const [full] =
			await client`SELECT hits, window_start FROM request_limits WHERE bucket = 'busy'`;
		expect(full.hits).toBe(2);
		expect(full.window_start).toEqual(reset.window_start);
	}
);
