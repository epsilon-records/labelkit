import { sql } from 'drizzle-orm';
import type { Database } from './index';

export async function countSignInHit(
	database: Database,
	bucket: string,
	maxHits: number,
	windowSeconds: number,
	sweep = Math.random() < 1 / 32
): Promise<number> {
	return database.transaction(async (tx) => {
		const [row] = await tx.execute<{ wait: number }>(
			sql`select app.hit_rate_limit(${bucket}, ${maxHits}::integer, make_interval(secs => ${windowSeconds}::double precision)) as wait`
		);
		if (!Number.isSafeInteger(row?.wait) || row.wait < 0)
			throw new Error('request limiter gave no answer');

		// Amortise cleanup across hits. Keep the longest configured window and leave
		// other limiters alone. Lock candidates so a concurrent reset cannot be lost.
		if (sweep) {
			await tx.execute(sql`
				with expired as (
					select bucket from public.request_limits
					where bucket like 'signin:%' and window_start < now() - interval '24 hours'
					limit 64 for update skip locked
				)
				delete from public.request_limits r using expired where r.bucket = expired.bucket
			`);
		}
		return row.wait;
	});
}
