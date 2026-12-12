/**
 * Request limits (labelkit#292, knowledge labelkit 0061).
 *
 * One database-backed limiter serves every limit: the table `request_limits` and the function
 * `app.hit_rate_limit(bucket, max_hits, win)` (drizzle/0045_request_limits.sql). No per-process
 * counters. The numbers live here, in config, so they can be tuned without touching call sites.
 *
 * Invitations are enforced inside the database by a trigger on `org_invitations`, so the 20 in 24 hours
 * per label holds whatever code inserts them; `invite_per_label_per_day` below must match the
 * literal in that trigger (the migration says so, and a new migration changes it). The other
 * numbers are recorded for the later limits (sign-in, uploads) that will call `app.hit_rate_limit`.
 */

export const REQUEST_LIMITS = {
	/** Invitations a label can send in 24 hours (0061). Mirrored in the trigger of migration 0045. */
	invite_per_label_per_day: 20,
	/** Sign-in and sign-up forms, per address, an hour (0061). Not wired yet. */
	signin_per_address_per_hour: 5,
	/** Sign-in and sign-up forms, per client, an hour (0061). Not wired yet. */
	signin_per_client_per_hour: 20,
	/** Unfinished master uploads a label may have open (0061). Not wired yet. */
	open_uploads_per_label: 10
} as const;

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
