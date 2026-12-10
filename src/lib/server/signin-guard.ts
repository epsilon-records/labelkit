import { fail, type ActionFailure } from '@sveltejs/kit';
import { RateLimitedError, checkSignInLimits, type HitRateLimit } from './request-limits';

/**
 * The request limits of the sign-in and sign-up forms (labelkit#292 part 2, knowledge labelkit
 * 0061), run before any Supabase call. Null means go on. A refusal answers 429 with the form's
 * `{ error }` shape and says when to retry; it depends only on how often this address and this
 * client have tried, never on whether the address has an account. If the counter itself fails,
 * nothing is sent to Supabase and the answer is the same 503 for every address (as part 1: no
 * counted hit, no work).
 */
export async function signInLimitFailure(
	locals: { hitRateLimit: HitRateLimit },
	getClientAddress: () => string,
	email: string
): Promise<ActionFailure<{ error: string }> | null> {
	try {
		await checkSignInLimits(locals.hitRateLimit, { email, clientAddress: getClientAddress() });
		return null;
	} catch (error) {
		if (error instanceof RateLimitedError) {
			return fail(429, { error: `Too many attempts. Try again in ${waitText(error)}.` });
		}
		// Class only, never the address.
		console.warn(JSON.stringify({ level: 'warn', msg: 'sign-in limiter unavailable' }));
		return fail(503, { error: 'Sign-in is unavailable right now. Try again shortly.' });
	}
}

function waitText(error: RateLimitedError): string {
	return error.message.replace(/^Too many requests\. Try again in /, '').replace(/\.$/, '');
}
