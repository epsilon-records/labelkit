/**
 * Request limits (labelkit#292, knowledge labelkit 0061).
 *
 * Time windows use the table `request_limits` and the function
 * `app.hit_rate_limit(bucket, max_hits, win)` (drizzle/0046_request_limits.sql). No per-process
 * counters. The numbers live here, in config, so they can be tuned without touching call sites.
 *
 * The members action and the trigger on `org_invitations` share the same invite:<org id> bucket, so the 20 in 24 hours
 * per label holds whatever code inserts them; `invite_per_label_per_day` below must match the
 * literal in that trigger (the migration says so, and a new migration changes it). Open uploads use
 * the live pending count under a label lock. The sign-in and sign-up forms call the
 * time-window limiter through `checkSignInLimits` below.
 */

export const REQUEST_LIMITS = {
	/** Invitations a label can send in 24 hours (0061). Mirrored in the trigger of migration 0046. */
	invite_per_label_per_day: 20,
	/** Sign-in and sign-up forms, per address, an hour (0061). */
	signin_per_address_per_hour: 5,
	/** Sign-in and sign-up forms, per client, an hour (0061). */
	signin_per_client_per_hour: 20,
	/** Unfinished master uploads a label may have open (0061). */
	open_uploads_per_label: 10
} as const;

/** The window of the sign-in and sign-up limits, in seconds (0061: "an hour"). */
export const SIGNIN_WINDOW_SECONDS = 3600;

/** Hours since start or last part signing before a pending upload expires (0061). */
export const UPLOAD_IDLE_HOURS = 24;

export type RequestLimitName = keyof typeof REQUEST_LIMITS;

/** SQLSTATE the limiter's refusals carry. */
export const RATE_LIMIT_SQLSTATE = 'LK429';

/** A request the limiter refused; says how long to wait. */
export class RateLimitedError extends Error {
	readonly retryAfterSeconds: number;
	constructor(retryAfterSeconds: number) {
		super(`Too many requests. Try again in ${formatWait(retryAfterSeconds)}.`);
		this.name = 'RateLimitedError';
		this.retryAfterSeconds = retryAfterSeconds;
	}
}

/** "5 minutes", "2 hours": the wait rounded up to the unit people think in. */
export function formatWait(seconds: number): string {
	if (seconds < 60) return seconds === 1 ? '1 second' : `${seconds} seconds`;
	if (seconds < 3600) {
		const minutes = Math.ceil(seconds / 60);
		return minutes === 1 ? '1 minute' : `${minutes} minutes`;
	}
	const hours = Math.ceil(seconds / 3600);
	return hours === 1 ? '1 hour' : `${hours} hours`;
}

type PgLike = { code?: unknown; message?: unknown; cause?: unknown };

/**
 * Maps a database refusal from the limiter to a RateLimitedError; null for any other error.
 * Looks through `cause`, where Drizzle puts the driver's error.
 */
export function rateLimitFromError(error: unknown): RateLimitedError | null {
	let current: unknown = error;
	for (let depth = 0; depth < 4 && current && typeof current === 'object'; depth += 1) {
		const e = current as PgLike;
		if (e.code === RATE_LIMIT_SQLSTATE && typeof e.message === 'string') {
			const match = /^rate_limited retry_after=(\d+)$/.exec(e.message);
			const seconds = match ? Number(match[1]) : NaN;
			if (Number.isSafeInteger(seconds)) return new RateLimitedError(Math.max(1, seconds));
		}
		current = e.cause;
	}
	return null;
}

/** Runs a database write; a limiter refusal becomes a RateLimitedError, anything else rethrows. */
export async function withRateLimit<T>(run: () => Promise<T>): Promise<T> {
	try {
		return await run();
	} catch (error) {
		throw rateLimitFromError(error) ?? error;
	}
}

/** Counts one hit on `bucket` and answers the seconds to wait: 0 when allowed (see `app.hit_rate_limit`). */
export type HitRateLimit = (
	bucket: string,
	maxHits: number,
	windowSeconds: number
) => Promise<number>;

/** Lowercased, trimmed: "A@x.test " and "a@x.test" share one bucket. */
export function normaliseAddress(email: string): string {
	return email.trim().toLowerCase();
}

/** SHA-256 hex, so the counter table never holds an address or a client IP. */
async function digest(value: string): Promise<string> {
	const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
	return Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('');
}

/**
 * Limits for the sign-in and sign-up forms (labelkit#292 part 2, 0061): per client first, then per
 * address. Both forms share the same buckets, so the numbers hold across them. Throws a
 * RateLimitedError that says when to retry; a failing counter throws its own error and the caller
 * must not go on to Supabase (part 1's policy: no counted hit, no work). Refused hits are counted.
 */
export async function checkSignInLimits(
	hit: HitRateLimit,
	input: { email: string; clientAddress: string }
): Promise<void> {
	const client = await hit(
		`signin:client:${await digest(input.clientAddress)}`,
		REQUEST_LIMITS.signin_per_client_per_hour,
		SIGNIN_WINDOW_SECONDS
	);
	if (client > 0) throw new RateLimitedError(client);
	const address = await hit(
		`signin:address:${await digest(normaliseAddress(input.email))}`,
		REQUEST_LIMITS.signin_per_address_per_hour,
		SIGNIN_WINDOW_SECONDS
	);
	if (address > 0) throw new RateLimitedError(address);
}
