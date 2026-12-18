import { and, eq, isNull, ne, or, sql } from 'drizzle-orm';
import { JobStatus, type Job } from './audio/contract';
import type { AudioProvider } from './audio/provider';
import { recordSystemAudit, type Database, type Tx } from './audit';
import { audiokitJobs as jobs, type AudiokitJob } from './db/schema';

// Migration 0055 records a local cancellation even if the POST response was lost.
// An attempt is not proof AudioKit accepted anything. Never resubmit to find out.
export const withdrawn = and(
	eq(jobs.status, 'canceled'),
	sql`${jobs.error}->>'code' = 'consent_withdrawn'`,
	sql`exists (select 1 from audit_log a where a.org_id = ${jobs.orgId}
		and a.entity = 'audiokit_job' and a.entity_id = ${jobs.id}::text
		and a.actor_kind = 'system' and a.actor_id = 'system:audiokit'
		and a.action = 'consent_withdrawn')`
);
// A known remote job still needs the original client during rotation.
export const pendingWithdrawal = and(
	withdrawn,
	sql`${jobs.error} @> '{"cancelPending":true}'::jsonb`
);
const unknownSubmission = and(isNull(jobs.providerJobId), sql`${jobs.attempts} > 0`);
export const needsWithdrawalCheck = or(
	pendingWithdrawal,
	and(withdrawn, unknownSubmission, sql`${jobs.error}->>'blockedReason' is null`)
);

type Target = Pick<AudiokitJob, 'id' | 'orgId' | 'operation' | 'clientId' | 'providerJobId'>;
type Reason =
	| 'missing_provider_id'
	| 'client_unavailable'
	| 'provider_unavailable'
	| 'identity_mismatch'
	| 'invalid_status'
	| 'awaiting_cancellation';

// Row locks on distinct local jobs cannot arbitrate a conflicting provider ID.
// All binding paths take this transaction lock before checking the provider index.
// Normalize the UUID in PostgreSQL so case variants use the same lock.
export async function providerIdAvailable(tx: Tx, jobId: string, providerId: string) {
	await tx.execute(
		sql`select pg_advisory_xact_lock(hashtextextended('audiokit-job:' || ${providerId}::uuid::text,0))`
	);
	const [bound] = await tx
		.select({ id: jobs.id })
		.from(jobs)
		.where(and(eq(jobs.providerJobId, providerId), ne(jobs.id, jobId)))
		.limit(1);
	return !bound;
}

export async function finishWithdrawal(
	tx: Tx,
	job: Target,
	remote: Job,
	source: 'webhook' | 'poll'
) {
	await tx
		.update(jobs)
		.set({
			providerJobId: remote.provider_job_id,
			error: { code: 'consent_withdrawn', cancelPending: false }
		})
		.where(and(eq(jobs.orgId, job.orgId), eq(jobs.id, job.id)));
	await recordSystemAudit(tx, {
		orgId: job.orgId,
		entity: 'audiokit_job',
		entityId: job.id,
		action: 'withdrawal_reconciled',
		after: { source, providerStatus: remote.status, providerJobId: remote.provider_job_id }
	});
}

// Only the original client may terminate the matching operation. Keep a
// running cancellation pending. A provider exception may contain credentials.
async function resolve(job: Target, provider: AudioProvider | null): Promise<Job | Reason> {
	if (!job.providerJobId) return 'missing_provider_id';
	if (!provider) return 'client_unavailable';
	const id = job.providerJobId;
	const matches = (remote: Job) =>
		remote?.job_id === job.id &&
		remote.provider_job_id === id &&
		remote.operation === job.operation;
	const terminal = (remote: Job) =>
		['succeeded', 'refused', 'failed', 'canceled'].includes(remote.status);
	try {
		const current = await provider.status(id);
		if (!matches(current)) return 'identity_mismatch';
		if (!JobStatus.safeParse(current.status).success) return 'invalid_status';
		if (terminal(current)) return current;
		const result = await provider.cancel(id);
		if (!matches(result)) return 'identity_mismatch';
		if (!JobStatus.safeParse(result.status).success) return 'invalid_status';
		return terminal(result) ? result : 'awaiting_cancellation';
	} catch {
		return 'provider_unavailable';
	}
}

export async function reconcileWithdrawal(
	db: Database,
	target: Target,
	lookup: (orgId: string, clientId: string | null) => Promise<AudioProvider | null>
) {
	// Resolve credentials outside the lock: the resolver uses its own connection.
	const provider =
		target.clientId && target.providerJobId
			? await lookup(target.orgId, target.clientId).catch(() => null)
			: null;
	return db.transaction(async (tx) => {
		// Serialize cancellation with signed terminal callbacks and competing sweeps.
		const [job] = await tx
			.select()
			.from(jobs)
			.where(and(eq(jobs.id, target.id), eq(jobs.orgId, target.orgId), needsWithdrawalCheck))
			.for('update', { skipLocked: true });
		if (
			!job ||
			job.clientId !== target.clientId ||
			job.providerJobId !== target.providerJobId ||
			job.operation !== target.operation
		)
			return { checked: 0, updated: 0 };
		const checked = provider ? 1 : 0;
		const result = await resolve(job, provider);
		if (typeof result !== 'string') {
			await finishWithdrawal(tx, job, result, 'poll');
			return { checked, updated: 1 };
		}
		// Audit transitions, not every scheduled retry of the same failure.
		const error = job.error as { blockedReason?: string };
		if (error.blockedReason !== result) {
			await tx
				.update(jobs)
				.set({
					error: {
						code: 'consent_withdrawn',
						cancelPending: !!job.providerJobId,
						blockedReason: result
					}
				})
				.where(and(eq(jobs.orgId, job.orgId), eq(jobs.id, job.id)));
			await recordSystemAudit(tx, {
				orgId: job.orgId,
				entity: 'audiokit_job',
				entityId: job.id,
				action: 'withdrawal_blocked',
				after: { reason: result }
			});
		}
		return { checked, updated: 0 };
	});
}
