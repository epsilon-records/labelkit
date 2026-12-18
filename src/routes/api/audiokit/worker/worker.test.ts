import { afterEach, expect, it, vi } from 'vitest';
import { submitQueuedJob } from '#lib/server/audiokit-jobs.js';
import { POST } from './+server.js';

vi.mock('#lib/server/db/client.js', () => ({ db: () => ({}) }));
vi.mock('#lib/server/storage/env.js', () => ({ masterStorage: () => ({}) }));
vi.mock('#lib/server/audiokit-env.js', () => ({ audiokitClientEnv: () => ({}) }));
vi.mock('#lib/server/audiokit-jobs.js', async (original) => ({
	...(await original<typeof import('#lib/server/audiokit-jobs.js')>()),
	dueQueuedJobs: async () => ['a1', 'b1', 'a2'].map((id) => ({ id, attempts: 0 })),
	submitQueuedJob: vi.fn()
}));

afterEach(() => {
	vi.restoreAllMocks();
	vi.clearAllMocks();
	vi.unstubAllEnvs();
	vi.useRealTimers();
});

it('shares the caller deadline across labels and leaves the next turn unclaimed', async () => {
	vi.stubEnv('WORKER_SECRET', 'worker');
	vi.useFakeTimers({ toFake: ['Date'] });
	const timer = vi.spyOn(AbortSignal, 'timeout');
	const request = new Request('https://labelkit.example/api/audiokit/worker', {
		method: 'POST',
		headers: {
			authorization: 'Bearer worker',
			// Two seconds already spent getting to the route.
			'x-worker-deadline-ms': String(Date.now() + 23_000)
		}
	});
	const submit = vi.mocked(submitQueuedJob).mockImplementation(async () => {
		vi.setSystemTime(Date.now() + 7_000);
		return { status: 'submitted' };
	});
	const response = await POST({ request } as never);
	expect(await response.json()).toMatchObject({ processed: 2 });
	expect(timer).toHaveBeenCalledWith(18_000);
	expect(submit.mock.calls.map((call) => call[3])).toEqual(['a1', 'b1']);
	expect(submit.mock.calls[0][6]?.signal).toBeInstanceOf(AbortSignal);
	expect(submit.mock.calls[1][6]?.signal).toBe(submit.mock.calls[0][6]?.signal);
});
