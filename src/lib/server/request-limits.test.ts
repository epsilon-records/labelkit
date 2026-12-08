import { describe, expect, it } from 'vitest';
import {
	REQUEST_LIMITS,
	RateLimitedError,
	formatWait,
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
