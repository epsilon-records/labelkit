import { describe, expect, it } from 'vitest';
import {
	REQUEST_LIMITS,
	RateLimitedError,
	checkSignInLimits,
	formatWait,
	normaliseAddress,
	rateLimitFromError,
	withRateLimit
} from './request-limits';

const refusal = (seconds: number) =>
	Object.assign(new Error(`rate_limited retry_after=${seconds}`), { code: 'LK429' });

describe('request limit numbers', () => {
	it('match knowledge labelkit 0061', () => {
		expect(REQUEST_LIMITS).toEqual({
			invite_per_label_per_day: 20,
			signin_per_address_per_hour: 5,
			signin_per_client_per_hour: 20,
			open_uploads_per_label: 10
		});
	});
});

describe('rateLimitFromError', () => {
	it('reads the retry time from the refusal', () => {
		const mapped = rateLimitFromError(refusal(3600));
		expect(mapped).toBeInstanceOf(RateLimitedError);
		expect(mapped?.retryAfterSeconds).toBe(3600);
	});

	it('finds the refusal inside a Drizzle wrapper', () => {
		const wrapped = Object.assign(new Error('Failed query: insert into ...'), {
			cause: refusal(90)
		});
		expect(rateLimitFromError(wrapped)?.retryAfterSeconds).toBe(90);
	});

	it('never reports less than a second', () => {
		expect(rateLimitFromError(refusal(0))?.retryAfterSeconds).toBe(1);
	});

	it('ignores other errors, including other codes with the same words', () => {
		expect(rateLimitFromError(new Error('boom'))).toBeNull();
		expect(
			rateLimitFromError(Object.assign(new Error('rate_limited retry_after=5'), { code: '23505' }))
		).toBeNull();
		expect(rateLimitFromError(Object.assign(new Error('x'), { code: 'LK429' }))).toBeNull();
		expect(rateLimitFromError(null)).toBeNull();
		expect(rateLimitFromError('LK429')).toBeNull();
	});

	it('leaves a malformed wait unmasked', () => {
		const fraction = refusal(0);
		fraction.message = 'rate_limited retry_after=1.5';
		expect(rateLimitFromError(fraction)).toBeNull();
		const huge = refusal(0);
		huge.message = `rate_limited retry_after=${'9'.repeat(400)}`;
		expect(rateLimitFromError(huge)).toBeNull();
		const unsafe = refusal(0);
		unsafe.message = 'rate_limited retry_after=99999999999999999999';
		expect(rateLimitFromError(unsafe)).toBeNull();
		const wrapped = refusal(0);
		wrapped.message = 'xx rate_limited retry_after=5';
		expect(rateLimitFromError(wrapped)).toBeNull();
	});

	it('survives a cause loop', () => {
		const a: { code?: string; cause?: unknown } = {};
		a.cause = a;
		expect(rateLimitFromError(a)).toBeNull();
	});
});

describe('formatWait', () => {
	it('rounds up to the unit people think in', () => {
		expect(formatWait(1)).toBe('1 second');
		expect(formatWait(59)).toBe('59 seconds');
		expect(formatWait(61)).toBe('2 minutes');
		expect(formatWait(3600)).toBe('1 hour');
		expect(formatWait(86400)).toBe('24 hours');
	});
});

describe('withRateLimit', () => {
	it('passes a result through', async () => {
		await expect(withRateLimit(async () => 7)).resolves.toBe(7);
	});

	it('turns a refusal into a typed error with the wait', async () => {
		await expect(
			withRateLimit(async () => {
				throw refusal(120);
			})
		).rejects.toMatchObject({ name: 'RateLimitedError', retryAfterSeconds: 120 });
	});

	it('rethrows anything else untouched', async () => {
		const other = new Error('nope');
		await expect(
			withRateLimit(async () => {
				throw other;
			})
		).rejects.toBe(other);
	});
});

/** An in-memory stand-in for app.hit_rate_limit: fixed window, one hour, same arithmetic. */
function memoryLimiter() {
	const counts = new Map<string, number>();
	const buckets: string[] = [];
	const hit = async (bucket: string, max: number, windowSeconds: number) => {
		buckets.push(bucket);
		const n = (counts.get(bucket) ?? 0) + 1;
		counts.set(bucket, n);
		return n <= max ? 0 : windowSeconds - 120;
	};
	return { hit, buckets };
}

describe('checkSignInLimits', () => {
	const client = '203.0.113.7';

	it('lets the first five attempts for an address through', async () => {
		const { hit } = memoryLimiter();
		for (let i = 0; i < 5; i += 1) {
			await expect(
				checkSignInLimits(hit, { email: 'a@x.test', clientAddress: client })
			).resolves.toBeUndefined();
		}
	});

	it('refuses the sixth attempt for an address and says when to retry', async () => {
		const { hit } = memoryLimiter();
		for (let i = 0; i < 5; i += 1)
			await checkSignInLimits(hit, { email: 'a@x.test', clientAddress: client });
		const refused = await checkSignInLimits(hit, {
			email: 'a@x.test',
			clientAddress: client
		}).catch((e) => e);
		expect(refused).toBeInstanceOf(RateLimitedError);
		expect(refused.retryAfterSeconds).toBe(3480);
		expect(refused.message).toBe('Too many requests. Try again in 58 minutes.');
	});

	it('counts one address in any case and with stray spaces', async () => {
		const { hit } = memoryLimiter();
		const spellings = ['a@x.test', 'A@X.TEST', ' a@x.test', 'a@x.test ', 'A@x.test'];
		for (const email of spellings) await checkSignInLimits(hit, { email, clientAddress: client });
		await expect(
			checkSignInLimits(hit, { email: 'a@X.test', clientAddress: client })
		).rejects.toBeInstanceOf(RateLimitedError);
		expect(normaliseAddress(' A@X.Test ')).toBe('a@x.test');
	});

	it('refuses the 21st attempt from one client, whatever the address', async () => {
		const { hit } = memoryLimiter();
		for (let i = 0; i < 20; i += 1) {
			await checkSignInLimits(hit, { email: `user${i}@x.test`, clientAddress: client });
		}
		await expect(
			checkSignInLimits(hit, { email: 'user21@x.test', clientAddress: client })
		).rejects.toMatchObject({ name: 'RateLimitedError', retryAfterSeconds: 3480 });
	});

	it('leaves a different address and a different client unaffected', async () => {
		const { hit } = memoryLimiter();
		for (let i = 0; i < 6; i += 1) {
			await checkSignInLimits(hit, { email: 'a@x.test', clientAddress: client }).catch(() => {});
		}
		await expect(
			checkSignInLimits(hit, { email: 'b@x.test', clientAddress: client })
		).resolves.toBeUndefined();
		await expect(
			checkSignInLimits(hit, { email: 'a@x.test', clientAddress: '198.51.100.9' })
		).rejects.toBeInstanceOf(RateLimitedError);
		const other = memoryLimiter();
		await expect(
			checkSignInLimits(other.hit, { email: 'a@x.test', clientAddress: '198.51.100.9' })
		).resolves.toBeUndefined();
	});

	it('uses the configured numbers and never writes an address or IP into a bucket', async () => {
		const { hit, buckets } = memoryLimiter();
		const seen: Array<[number, number]> = [];
		const spy: typeof hit = async (b, max, win) => {
			seen.push([max, win]);
			return hit(b, max, win);
		};
		await checkSignInLimits(spy, { email: 'secret@x.test', clientAddress: client });
		expect(seen).toEqual([
			[20, 3600],
			[5, 3600]
		]);
		expect(buckets.join(' ')).not.toMatch(/secret|x\.test|203\.0/);
		expect(buckets.every((b) => /^signin:(client|address):[0-9a-f]{64}$/.test(b))).toBe(true);
	});

	it('does not leak a counter failure as a refusal; the caller sees the error', async () => {
		const boom = new Error('db down');
		await expect(
			checkSignInLimits(
				async () => {
					throw boom;
				},
				{ email: 'a@x.test', clientAddress: client }
			)
		).rejects.toBe(boom);
	});
});
