import { describe, expect, it, vi } from 'vitest';
import { AudioKitClient } from './client';
import { AudioProviderError } from './provider';

it.each(['headers', 'body'])(
	'aborts a stalled submission during %s without replaying it',
	async (stage) => {
		const controller = new AbortController();
		const timeout = vi.spyOn(AbortSignal, 'timeout').mockReturnValue(controller.signal);
		try {
			const fetchImpl = vi.fn<typeof fetch>(async (_, init) => {
				const signal = init!.signal!;
				const stalled = <T>() =>
					new Promise<T>((_, reject) => {
						signal.addEventListener('abort', () => reject(signal.reason), { once: true });
						controller.abort(new DOMException('Timed out', 'TimeoutError'));
					});
				if (stage === 'headers') return stalled<Response>();
				const response = new Response();
				response.text = () => stalled<string>();
				return response;
			});
			const client = new AudioKitClient(
				'https://api.example',
				'test-key',
				'test-secret',
				fetchImpl
			);
			const pending = client.submit({
				job_id: 'test-job',
				operation: 'probe',
				input: { url: 'https://input.example/audio.wav', sha256: 'a'.repeat(64) }
			});
			expect(timeout).toHaveBeenCalledWith(20_000);
			expect(fetchImpl.mock.calls[0][1]?.signal).toBe(controller.signal);
			await expect(pending).rejects.toMatchObject({ name: 'TimeoutError' });
			expect(fetchImpl).toHaveBeenCalledTimes(1);
		} finally {
			timeout.mockRestore();
		}
	}
);

it('honours the earlier batch cancellation without retrying', async () => {
	const batch = new AbortController();
	const fetchImpl = vi.fn<typeof fetch>(async (_, init) => {
		batch.abort();
		init?.signal?.throwIfAborted();
		return Response.json({});
	});
	const client = new AudioKitClient('https://api.example', 'test-key', 'test-secret', fetchImpl);
	await expect(
		client.submit(
			{
				job_id: 'test-job',
				operation: 'probe',
				input: { url: 'https://input.example/audio.wav', sha256: 'a'.repeat(64) }
			},
			batch.signal
		)
	).rejects.toMatchObject({ name: 'AbortError' });
	expect(fetchImpl).toHaveBeenCalledTimes(1);
});

function limitedClient(retryAfter?: string, status = 429) {
	const fetchImpl = vi
		.fn<typeof fetch>()
		.mockResolvedValue(
			Response.json(
				{ error: { code: 'rate_limited', message: 'Too much traffic' } },
				{ status, headers: retryAfter === undefined ? {} : { 'Retry-After': retryAfter } }
			)
		);
	return {
		client: new AudioKitClient('https://api.example', 'test-key', 'test-secret', fetchImpl),
		fetchImpl
	};
}

describe('AudioKit rate-limit responses', () => {
	it.each(['capabilities', 'submit', 'status', 'cancel'] as const)(
		'%s preserves the code and delay without retrying',
		async (method) => {
			const { client, fetchImpl } = limitedClient('3');
			const request =
				method === 'submit'
					? client.submit({
							job_id: 'test-job',
							operation: 'probe',
							input: { url: 'https://input.example/audio.wav', sha256: 'a'.repeat(64) }
						})
					: method === 'capabilities'
						? client.capabilities()
						: client[method]('test-provider-job');
			await expect(request).rejects.toBeInstanceOf(AudioProviderError);
			await expect(request).rejects.toMatchObject({
				code: 'rate_limited',
				message: 'AudioKit returned 429',
				retryAfterSeconds: 3
			});
			expect(fetchImpl).toHaveBeenCalledTimes(1);
		}
	);

	it.each([
		undefined,
		'0',
		'-1',
		'1.5',
		'1e2',
		'Infinity',
		'9007199254740992',
		'Wed, 21 Oct 2015 07:28:00 GMT'
	])('ignores an absent or invalid delay (%s)', async (header) => {
		const { client } = limitedClient(header);
		await expect(client.capabilities()).rejects.toMatchObject({
			code: 'rate_limited',
			retryAfterSeconds: undefined
		});
	});

	it('preserves the minimum delay of one second', async () => {
		const { client } = limitedClient('1');
		await expect(client.capabilities()).rejects.toMatchObject({ retryAfterSeconds: 1 });
	});

	it('does not attach a rate-limit delay to other failures', async () => {
		const { client } = limitedClient('3', 503);
		await expect(client.capabilities()).rejects.toMatchObject({ retryAfterSeconds: undefined });
	});
});

it.each([
	'files_unavailable',
	'file_too_large',
	'storage_quota_exceeded',
	'file_not_ready',
	'file_in_use',
	'file_hash_mismatch',
	'unknown_future_code'
])('handles %s without forwarding the provider message', async (code) => {
	const client = new AudioKitClient('https://api.example', 'test-key', 'test-secret', async () =>
		Response.json({ error: { code, message: 'test-secret' } }, { status: 409 })
	);
	await expect(client.status('job')).rejects.toMatchObject({
		code: code === 'unknown_future_code' ? 'internal' : code,
		message: 'AudioKit returned 409'
	});
});

it.each([
	new Response('Bearer test-key', { status: 502 }),
	Response.json({ error: { code: 'test-key', message: 'test-secret' } }, { status: 401 }),
	Response.json({ error: { code: 'internal', message: 'test-key' } })
])('does not expose echoed credentials in an AudioKit response', async (response) => {
	const client = new AudioKitClient(
		'https://api.example',
		'test-key',
		'test-secret',
		async () => response
	);
	const failure = await client.status('job').catch((err: unknown) => err);
	expect(failure).toBeInstanceOf(AudioProviderError);
	expect(String(failure) + JSON.stringify(failure)).not.toMatch(/test-key|test-secret/);
});
