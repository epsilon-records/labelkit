import { beforeEach, describe, expect, it, vi } from 'vitest';

let signupEnabled = true;
vi.mock('$app/env/private', () => ({
	get SIGNUP_ENABLED() {
		return signupEnabled;
	}
}));

const { actions } = await import('./+page.server.js');

async function submit(
	email: string,
	hitRateLimit: (b: string, m: number, w: number) => Promise<number>
) {
	const signInWithOtp = vi.fn(async () => ({ data: {}, error: null }));
	const body = new FormData();
	body.set('email', email);
	const outcome = await actions.default({
		request: new Request('https://labelkit.test/signup', { method: 'POST', body }),
		locals: { supabase: { auth: { signInWithOtp } }, hitRateLimit },
		getClientAddress: () => '203.0.113.7',
		url: new URL('https://labelkit.test/signup')
	} as never);
	return { outcome, signInWithOtp };
}

describe('signup action request limits', () => {
	beforeEach(() => {
		signupEnabled = true;
	});

	it('refuses the sixth attempt for an address with the retry time, before Supabase', async () => {
		const counts = new Map<string, number>();
		const hit = async (bucket: string, max: number) => {
			const n = (counts.get(bucket) ?? 0) + 1;
			counts.set(bucket, n);
			return n <= max ? 0 : 7200;
		};
		for (let i = 0; i < 5; i += 1) {
			expect((await submit('a@example.test', hit)).outcome).toEqual({ sent: 'a@example.test' });
		}
		const { outcome, signInWithOtp } = await submit('a@example.test', hit);
		expect(outcome).toMatchObject({
			status: 429,
			data: { error: 'Too many attempts. Try again in 2 hours.' }
		});
		expect(signInWithOtp).not.toHaveBeenCalled();
	});

	it('answers 503 and sends nothing when the counter fails', async () => {
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		const { outcome, signInWithOtp } = await submit('a@example.test', async () => {
			throw new Error('db down');
		});
		expect(outcome).toMatchObject({ status: 503 });
		expect(signInWithOtp).not.toHaveBeenCalled();
	});

	it('does not count anything while sign-up is closed', async () => {
		signupEnabled = false;
		const hit = vi.fn(async () => 0);
		const { outcome } = await submit('a@example.test', hit);
		expect(outcome).toMatchObject({ status: 403 });
		expect(hit).not.toHaveBeenCalled();
	});
});
