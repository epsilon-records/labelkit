import { json, error } from '@sveltejs/kit';
import { and, eq } from 'drizzle-orm';
import { providerResolver } from '#lib/server/audiokit-clients.js';
import { audiokitClientEnv } from '#lib/server/audiokit-env.js';
import {
	dueQueuedJobs,
	submissionBudget,
	submitQueuedJob,
	MAX_ATTEMPTS,
	MIN_RETRY_DELAY_MS
} from '#lib/server/audiokit-jobs.js';
import { db as adminDb } from '#lib/server/db/client.js';
import { recordSystemAudit } from '#lib/server/audit.js';
import { audiokitJobs } from '#lib/server/db/schema.js';
import { masterStorage } from '#lib/server/storage/env.js';
import { isAuthorizedWorkerRequest } from '#lib/server/worker-auth.js';
import type { RequestHandler } from './$types';

/**
 * Background worker that processes queued AudioKit jobs. This endpoint should be called
 * by a cron job (e.g., Netlify Scheduled Functions or external cron service) to pick up
 * queued jobs and submit them to AudioKit.
 *
 * Authentication: requires a bearer token that matches WORKER_SECRET env var.
 */

const MAX_JOBS_PER_RUN = 10;

export const POST: RequestHandler = async ({ request }) => {
	// Machine endpoint: the shared WORKER_SECRET bearer token (worker-auth.ts).
	if (!isAuthorizedWorkerRequest(request)) {
		throw error(401, 'Unauthorized');
	}

	const budget = submissionBudget(request);
	const storage = masterStorage();
	if (!storage) {
		throw error(503, 'Storage not configured');
	}

	const clientEnv = audiokitClientEnv();
	if (!clientEnv) {
		throw error(503, 'AudioKit client not configured');
	}

	const db = adminDb();
	const providers = providerResolver(db, clientEnv);
	const now = new Date();

	const queuedJobs = await dueQueuedJobs(db, now, MIN_RETRY_DELAY_MS, MAX_JOBS_PER_RUN);

	const results = [];
	for (const job of queuedJobs) {
		if (!budget.canStart()) break;
		// Skip if too many attempts
		if (job.attempts >= MAX_ATTEMPTS) {
			// Machine write: audit the terminal status change in the same transaction (0014).
			await db.transaction(async (tx) => {
				const [failed] = await tx
					.update(audiokitJobs)
					.set({
						status: 'failed',
						error: { code: 'max_attempts', message: 'Job failed after maximum retry attempts' },
						finishedAt: now
					})
					.where(
						and(
							eq(audiokitJobs.id, job.id),
							eq(audiokitJobs.status, 'queued'),
							eq(audiokitJobs.attempts, job.attempts)
						)
					)
					.returning({ id: audiokitJobs.id });
				if (!failed) return;
				await recordSystemAudit(tx, {
					orgId: job.orgId,
					entity: 'audiokit_job',
					entityId: job.id,
					action: 'max_attempts',
					after: { status: 'failed' }
				});
			});
			results.push({ jobId: job.id, status: 'failed', reason: 'max_attempts' });
			continue;
		}

		try {
			const outcome = await submitQueuedJob(
				db,
				storage,
				providers,
				job.id,
				request.url,
				new Date(),
				budget
			);

			results.push(
				outcome.status !== 'failed'
					? { jobId: job.id, status: outcome.status }
					: { jobId: job.id, status: 'failed', reason: outcome.code }
			);
		} catch {
			results.push({ jobId: job.id, status: 'error', error: 'AudioKit submission failed' });
		}
	}

	return json({ processed: results.length, results });
};
