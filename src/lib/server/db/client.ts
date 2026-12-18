import { inviteAccountId } from './invite-account';
import { countSignInHit } from './signin-limits';
import { DATABASE_URL } from '$app/env/private';
import { createDb, declareParams, schema } from './index';

let instance: ReturnType<typeof createDb> | undefined;
let authEmailDatabase: ReturnType<typeof createDb> | undefined;
let signInDatabase: ReturnType<typeof createDb> | undefined;

/** Lazily created so `vite build` never opens a connection. */
export function db() {
	instance ??= createDb(DATABASE_URL);
	return instance;
}

/**
 * The Send Email auth hook's runner (EPSILON-147): each call is one transaction as labelkit_auth_email,
 * which can only read the org ids of one account through app_auth_email.member_org_ids(). The hook
 * has no signed-in user, so it cannot run as labelkit_app, and it never gets the owner connection.
 */
export function authEmailRunner(): Scoped {
	// Limited invitations hold a catalogue connection while Auth calls back into
	// this hook. The hook must still make progress if every such connection is busy.
	return (fn) => {
		authEmailDatabase ??= createDb(DATABASE_URL, { max: 2 });
		return authEmailDatabase.transaction(async (tx) => {
			await setAuthEmailRole(tx);
			return fn(tx);
		});
	};
}

// Separate small pool: no catalogue workload can queue anonymous metrics behind product queries.
// At most two ingest + one maintenance callers reach this pool; connection setup times out in 1s.
import postgres from 'postgres';
import { drizzle } from 'drizzle-orm/postgres-js';
import { setAuthEmailRole, setMetricsRole, type MetricsRole, type Scoped } from './scoped';
let metricsDatabase: ReturnType<typeof createDb> | undefined;
let metricsActive = 0;
export function metricsRunner(role: MetricsRole): Scoped {
	return async (fn) => {
		if (metricsActive >= 3) throw new Error('metrics unavailable');
		metricsActive++;
		try {
			if (!metricsDatabase) {
				const pool = postgres(DATABASE_URL, {
					max: 3,
					prepare: false,
					connect_timeout: 1,
					queue_timeout: 1,
					connection: {
						statement_timeout: 250,
						lock_timeout: 100,
						idle_in_transaction_session_timeout: 1000
					},
					onnotice: () => {}
				});
				metricsDatabase = drizzle(declareParams(pool), { schema });
			}
			// postgres-js 4 removes timed-out begin/reserve operations from its queue BEFORE
			// execution; no Promise.race can leave a late query running in the background.
			return await metricsDatabase.transaction(async (tx) => {
				await setMetricsRole(tx, role);
				return fn(tx);
			});
		} finally {
			metricsActive--;
		}
	};
}

/**
 * Counts one hit on a request-limit bucket (labelkit#292, knowledge labelkit 0061) and answers the
 * seconds to wait, 0 when allowed. app.hit_rate_limit is closed to every application role, so the
 * signed-out sign-in and sign-up forms reach it only through this owner-connection call, handed to
 * routes by the request hook as `locals.hitRateLimit`.
 */
export async function hitRateLimit(
	bucket: string,
	maxHits: number,
	windowSeconds: number
): Promise<number> {
	// Bound connection setup, pool waits and blocked rows independently of catalogue traffic.
	if (!signInDatabase) {
		const pool = postgres(DATABASE_URL, {
			max: 3,
			prepare: false,
			connect_timeout: 1,
			queue_timeout: 1,
			connection: {
				statement_timeout: 1000,
				lock_timeout: 500,
				idle_in_transaction_session_timeout: 2000
			}
		});
		signInDatabase = drizzle(declareParams(pool), { schema });
	}
	return countSignInHit(signInDatabase, bucket, maxHits, windowSeconds);
}

// A limited invite already holds a catalogue connection and a seat lock. Keep this
// read independent, time-bounded and private. No application role gets Auth grants.
let invitePool: postgres.Sql | undefined;
export async function findInviteAccount(email: string): Promise<string | null> {
	invitePool ??= postgres(DATABASE_URL, {
		max: 2,
		prepare: false,
		connect_timeout: 1,
		queue_timeout: 1,
		connection: { statement_timeout: 1000, lock_timeout: 500 }
	});
	try {
		return await inviteAccountId(invitePool, email);
	} catch {
		// Driver errors may contain the bound address.
		throw new Error('Invitation account lookup failed');
	}
}
