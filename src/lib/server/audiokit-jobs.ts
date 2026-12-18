import { and, asc, desc, eq, isNull, lt, lte, or, sql } from 'drizzle-orm';
import { z } from 'zod';
import type { ApiErrorCode, Job, Operation } from './audio/contract';
import { OPERATIONS, PARAMS_SCHEMAS } from './audio/contract';
import { AudioProviderError } from './audio/provider';
import { pendingWithdrawal, type providerResolver } from './audiokit-clients';
import { type Actor, type Database, recordSystemAudit, withAudit } from './audit';
import { audiokitJobs, masters, recordings, type Role } from './db/schema';
import { uuidv7 } from './db/uuidv7';
import { authorize } from './rights';
import { hasScope } from './rbac';
import { CREATE_ONCE_HEADERS, type MasterStorage } from './storage/r2';

/**
 * AudioKit job submission (EPSILON-30). Users queue analysis jobs for a recording's master;
 * a background worker picks up queued jobs, issues R2 presigned URLs, submits to AudioKit,
 * and stores the provider_job_id. Webhooks from AudioKit update job status.
 */

export type JobsCtx = { orgId: string; role: Role; actor: Actor };

export class JobError extends Error {
	constructor(
		readonly status: 400 | 402 | 403 | 404 | 409 | 422,
		message: string
	) {
		super(message);
	}
}

export function canSubmitJobs(role: Role) {
	return role !== 'agent' && hasScope(role, 'catalog:write');
}

function assertCanSubmit(ctx: JobsCtx) {
	if (!canSubmitJobs(ctx.role)) {
		throw new JobError(403, `Your role (${ctx.role}) cannot submit AudioKit jobs.`);
	}
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

// A new contract operation needs an explicit rights classification before dispatch.
const gatedPurpose = {
	probe: null,
	loudness: null,
	waveform: null,
	transcode: null,
	preview: null,
	normalize: null,
	tempo: null,
	key: null,
	fingerprint: null,
	analyze: null,
	tags: null,
	stems: 'stem_separation'
} as const satisfies Record<Operation, string | null>;

// Derived from the contract so a newly supported operation cannot be forgotten here.
export const QueueJobRequest = z.object({
	operation: z.enum(Object.keys(OPERATIONS) as [Operation, ...Operation[]]),
	params: z.record(z.string(), z.unknown()).nullable().optional()
});

export type QueueJobResult = {
	jobId: string;
	status: 'queued';
	operation: Operation;
};

/** Role, request shape and params, checked before any database work. */
function parseQueueInput(ctx: JobsCtx, input: unknown) {
	assertCanSubmit(ctx);
	const parsed = QueueJobRequest.safeParse(input);
	if (!parsed.success) throw new JobError(400, 'Invalid job request.');
	const { operation, params } = parsed.data;

	// Validate params against the operation's schema
	const opDef = OPERATIONS[operation];
	if (params == null) {
		if (opDef.paramsRequired) throw new JobError(400, `${operation} requires params`);
	} else {
		const schema = PARAMS_SCHEMAS[opDef.params];
		const validated = schema.safeParse(params);
		if (!validated.success) {
			throw new JobError(
				400,
				`Invalid params: ${validated.error.issues.map((i) => i.message).join(', ')}`
			);
		}
	}
	return { operation, params: params ?? null };
}

/**
 * Queue an AudioKit job for a recording's master. The background worker will submit it to
 * AudioKit with presigned URLs.
 */
export async function queueAudioKitJob(
	db: Database,
	ctx: JobsCtx,
	recordingId: string,
	masterId: string,
	input: unknown
): Promise<QueueJobResult> {
	const { operation, params } = parseQueueInput(ctx, input);

	if (!UUID.test(recordingId) || !UUID.test(masterId)) {
		throw new JobError(404, 'Recording or master not found');
	}

	return withAudit(db, ctx, async (tx, audit) => {
		// Check recording exists in this org
		const [rec] = await tx
			.select({ id: recordings.id })
			.from(recordings)
			.where(and(eq(recordings.orgId, ctx.orgId), eq(recordings.id, recordingId)));
		if (!rec) throw new JobError(404, 'Recording not found');

		// Check master exists for this recording and is ready
		const [master] = await tx
			.select({ id: masters.id, status: masters.status, recordingId: masters.recordingId })
			.from(masters)
			.where(
				and(
					eq(masters.orgId, ctx.orgId),
					eq(masters.id, masterId),
					eq(masters.recordingId, recordingId)
				)
			);
		if (!master) throw new JobError(404, 'Master not found');
		if (master.status !== 'ready') {
			throw new JobError(409, `Master is ${master.status}, not ready for processing`);
		}

		const purpose = gatedPurpose[operation];
		const decision = purpose ? await authorize(tx, ctx.orgId, recordingId, purpose) : null;
		// The application may arrive before migration 0055. Older decisions
		// cannot establish whether a withdrawal superseded the ownership basis.
		if (
			purpose &&
			(!decision?.allowed ||
				!decision.basis ||
				typeof decision.basis !== 'object' ||
				!('withdrawn' in decision.basis) ||
				decision.basis.withdrawn !== false)
		)
			throw new JobError(403, 'Processing requires current artist consent and master rights.');
		// Create queued job
		const id = uuidv7();
		await tx.insert(audiokitJobs).values({
			id,
			orgId: ctx.orgId,
			recordingId,
			masterId,
			operation,
			params,
			status: 'queued',
			authorizationId: decision?.id,
			requestedBy: ctx.actor.id
		});

		await audit({
			entity: 'audiokit_job',
			entityId: id,
			action: 'queue',
			after: { operation, status: 'queued' }
		});

		return {
			jobId: id,
			status: 'queued' as const,
			operation
		};
	});
}

export const NO_READY_MASTER = 'Upload a ready master before running analysis.';

/**
 * The recording page's Run / Re-run (EPSILON-145): queue a job on the recording's newest ready
 * master and return. It never calls AudioKit or R2: the per-minute worker submits the job
 * (decision 0013), so the request costs only database round trips.
 *
 * Production pays about 98 ms for each database round trip (functions in Ohio, database in
 * Frankfurt; knowledge labelkit/decisions/0029), so it is one statement: it picks the master,
 * writes the job and writes its audit row together. Both rows are written or neither is, so the
 * audit rule `withAudit` enforces holds without its savepoint, which cost two more round trips.
 * Run it under `locals.db`: RLS checks the master read, the job insert and the audit insert as
 * the signed-in member.
 */
export async function queueJobForLatestMaster(
	db: Database,
	ctx: JobsCtx,
	recordingId: string,
	input: unknown
): Promise<QueueJobResult> {
	const { operation, params } = parseQueueInput(ctx, input);
	// Any recording without a ready master answers the same, whether or not it exists.
	if (!UUID.test(recordingId)) throw new JobError(409, NO_READY_MASTER);

	if (gatedPurpose[operation]) {
		const [master] = await db
			.select({ id: masters.id })
			.from(masters)
			.where(
				and(
					eq(masters.orgId, ctx.orgId),
					eq(masters.recordingId, recordingId),
					eq(masters.status, 'ready')
				)
			)
			.orderBy(desc(masters.createdAt))
			.limit(1);
		if (!master) throw new JobError(409, NO_READY_MASTER);
		return queueAudioKitJob(db, ctx, recordingId, master.id, input);
	}
	const id = uuidv7();
	const after = JSON.stringify({ operation, status: 'queued' });
	const rows = (await db.execute(sql`
		with job as (
			insert into audiokit_jobs (id, org_id, recording_id, master_id, operation, params, requested_by)
			select ${id}::uuid, m.org_id, m.recording_id, m.id, ${operation}, ${
				params === null ? null : JSON.stringify(params)
			}::jsonb, ${ctx.actor.id}
			from masters m
			where m.org_id = ${ctx.orgId}::uuid and m.recording_id = ${recordingId}::uuid
				and m.status = 'ready'
			order by m.created_at desc
			limit 1
			returning id
		), audit as (
			insert into audit_log (id, org_id, actor_id, actor_kind, entity, entity_id, action, after)
			select ${uuidv7()}::uuid, ${ctx.orgId}::uuid, ${ctx.actor.id}, ${ctx.actor.kind}::actor_kind,
				'audiokit_job', job.id::text, 'queue', ${after}::jsonb
			from job
		)
		select id from job`)) as unknown as { id: string }[];
	if (rows.length === 0) throw new JobError(409, NO_READY_MASTER);
	return { jobId: id, status: 'queued' as const, operation };
}

export const MIN_RETRY_DELAY_MS = 60_000;
export const MAX_ATTEMPTS = 5;

/** One timer for the entire ordered batch. Allow five seconds for the final
 * database write and response, and don't start a submission with less than five. */
export function submissionBudget(request: Request) {
	const now = Date.now();
	const callerDeadline = Number(request.headers.get('x-worker-deadline-ms') ?? now + 25_000);
	const deadline =
		Math.min(now + 25_000, Number.isSafeInteger(callerDeadline) ? callerDeadline : now) - 5_000;
	const signal = AbortSignal.any([
		request.signal,
		AbortSignal.timeout(Math.max(0, deadline - now))
	]);
	return { signal, canStart: () => !signal.aborted && deadline - Date.now() >= 5_000 };
}

function due(now: Date, retryDelayMs: number) {
	return and(
		eq(audiokitJobs.status, 'queued'),
		or(
			isNull(audiokitJobs.lastAttemptAt),
			lte(audiokitJobs.lastAttemptAt, new Date(now.getTime() - retryDelayMs))
		)
	);
}

/** One due job per org before any org gets a second turn. Within each org prefer
 * fresh work to retries. Spare slots stay available to a single busy org. */
export function dueQueuedJobs(db: Database, now: Date, retryDelayMs: number, limit: number) {
	return db
		.select({ id: audiokitJobs.id, attempts: audiokitJobs.attempts, orgId: audiokitJobs.orgId })
		.from(audiokitJobs)
		.where(due(now, retryDelayMs))
		.orderBy(
			sql`row_number() over (partition by ${audiokitJobs.orgId}
				order by ${audiokitJobs.attempts}, ${audiokitJobs.requestedAt}, ${audiokitJobs.id})`,
			asc(audiokitJobs.requestedAt),
			asc(audiokitJobs.id)
		)
		.limit(limit);
}

/**
 * AudioKit stores plan and fair-use refusals against the job ID. A replay gets
 * the same refusal even after a reset. Transport throttling and unavailable
 * entitlements can succeed later and stay retryable. The two allowance
 * codes are deprecated in AudioKit's contract and no longer returned; they stay mapped so an
 * older AudioKit deploy still fails the job cleanly.
 */
export const PLAN_REFUSALS: Partial<Record<ApiErrorCode, string>> = {
	fair_use_exceeded: 'AudioKit refused the job: an account or service fair-use limit was reached.',
	job_allowance_exhausted:
		'AudioKit refused the job: the plan’s job allowance for this billing period is used up.',
	stem_allowance_exhausted:
		'AudioKit refused the job: the plan’s stem allowance for this billing period is used up.',
	no_active_plan: 'AudioKit refused the job: the AudioKit client has no active plan.',
	insufficient_credits:
		'AudioKit refused the job: the AudioKit account’s prepaid credits don’t cover it.'
};

export type SubmitOutcome =
	{ status: 'skipped' } | { status: 'submitted' } | { status: 'failed'; code: ApiErrorCode };

/**
 * Submit a queued job to AudioKit. Called by the background worker. Issues presigned URLs
 * for the master (input) and any outputs, then submits to AudioKit with the job_id as the
 * idempotency key. Stores the provider_job_id returned by AudioKit. A plan refusal
 * (`PLAN_REFUSALS`) marks the job failed and returns; any other error is thrown, and the
 * worker retries it.
 */
export async function submitQueuedJob(
	db: Database,
	storage: MasterStorage,
	providers: Pick<ReturnType<typeof providerResolver>, 'forSubmission' | 'forClient'>,
	jobId: string,
	webhookBase: string,
	now = new Date(),
	budget?: ReturnType<typeof submissionBudget>
): Promise<SubmitOutcome> {
	// Claim before resolving credentials or doing network I/O, including on stamped
	// retries. Postgres rechecks the predicate after waiting for a competing update.
	const [claim] = await db
		.update(audiokitJobs)
		.set({ attempts: sql`${audiokitJobs.attempts} + 1`, lastAttemptAt: now })
		.where(
			and(
				eq(audiokitJobs.id, jobId),
				due(now, MIN_RETRY_DELAY_MS),
				lt(audiokitJobs.attempts, MAX_ATTEMPTS),
				// Version marker for migration 0055. Older workers cannot send a decision.
				sql`case when ${audiokitJobs.operation} = 'stems'
					then to_regprocedure('app.guard_consent_dispatch()') is not null
					and set_config('app.consent_dispatch', ${audiokitJobs.id}::text, true) is not null
					else true end`
			)
		)
		.returning({ attempts: audiokitJobs.attempts });
	if (!claim) return { status: 'skipped' };
	// A slow response must not overwrite a newer attempt or a terminal state.
	const owned = and(
		eq(audiokitJobs.id, jobId),
		eq(audiokitJobs.status, 'queued'),
		eq(audiokitJobs.attempts, claim.attempts),
		// Unsent attempts can be returned. Their claim timestamps are never reused.
		eq(audiokitJobs.lastAttemptAt, now)
	);

	const [job] = await db
		.select({
			id: audiokitJobs.id,
			orgId: audiokitJobs.orgId,
			clientId: audiokitJobs.clientId,
			recordingId: audiokitJobs.recordingId,
			masterId: audiokitJobs.masterId,
			operation: audiokitJobs.operation,
			params: audiokitJobs.params,
			status: audiokitJobs.status,
			authorizationId: audiokitJobs.authorizationId,
			requestedBy: audiokitJobs.requestedBy,
			masterKey: masters.objectKey,
			masterSha256: masters.sha256,
			masterFileName: masters.fileName
		})
		.from(audiokitJobs)
		.innerJoin(
			masters,
			and(
				eq(audiokitJobs.masterId, masters.id),
				eq(audiokitJobs.orgId, masters.orgId),
				eq(audiokitJobs.recordingId, masters.recordingId)
			)
		)
		.where(owned);

	if (!job) throw new Error(`Job ${jobId} not found`);
	if (job.status !== 'queued') throw new Error(`Job ${jobId} is ${job.status}, not queued`);
	if (!job.masterSha256) throw new Error(`Master ${job.masterId} has no sha256`);

	const operation = job.operation as Operation;
	if (!Object.hasOwn(gatedPurpose, operation)) throw new Error('Unclassified AudioKit operation');
	const opDef = OPERATIONS[operation];
	const purpose = gatedPurpose[operation];
	const authorization =
		purpose && job.authorizationId ? { decision_id: job.authorizationId, purpose } : undefined;
	if (Boolean(purpose) !== Boolean(job.authorizationId)) {
		// Pre-upgrade jobs have no decision. Never invent one on retry.
		await db.transaction(async (tx) => {
			const [changed] = await tx
				.update(audiokitJobs)
				.set({
					status: 'canceled',
					finishedAt: new Date(),
					error: { code: 'authorization_invalid' }
				})
				.where(owned)
				.returning({ id: audiokitJobs.id });
			if (changed)
				await recordSystemAudit(tx, {
					orgId: job.orgId,
					entity: 'audiokit_job',
					entityId: job.id,
					action: 'authorization_invalid',
					after: { status: 'canceled' }
				});
		});
		return { status: 'skipped' };
	}
	// The org comes from the job row, which was written from the signed-in member's membership; it
	// is never read from a request.
	// AudioKit idempotency is per client. Never retry a stamped job under a different key.
	const { provider: audiokit, clientId } = job.clientId
		? { provider: await providers.forClient(job.orgId, job.clientId), clientId: job.clientId }
		: await providers.forSubmission(job.orgId);
	if (!audiokit) throw new Error('AudioKit client unavailable for this job.');
	if (clientId !== job.clientId) {
		// Keep the stamp durable even when the provider response is lost.
		const [stamped] = await db
			.update(audiokitJobs)
			.set({ clientId })
			.where(and(owned, eq(audiokitJobs.orgId, job.orgId), isNull(audiokitJobs.clientId)))
			.returning({ id: audiokitJobs.id });
		if (!stamped) throw new Error('AudioKit job already claimed.');
	}
	const webhookUrl = webhookUrlFor(webhookBase, clientId);

	// Issue presigned GET URL for the master (valid for 1 hour)
	const inputUrl = await storage.presignGet(job.masterKey, 3600);

	// Issue presigned PUT URLs for outputs (if any)
	// `presignPut` signs the create-once header into the URL, so storage refuses a PUT that lacks it.
	// AudioKit's output target carries the headers its signature needs; send them (A-31).
	const outputsMap: Record<string, { url: string; headers: Record<string, string> }> = {};
	for (const outputName of opDef.outputs) {
		// Outputs go in R2 under orgs/{orgId}/recordings/{recordingId}/audiokit/{jobId}/{outputName}
		const outputKey = `orgs/${job.orgId}/recordings/${job.recordingId}/audiokit/${job.id}/${outputName}`;
		outputsMap[outputName] = {
			url: await storage.presignPut(outputKey, 3600),
			headers: { ...CREATE_ONCE_HEADERS }
		};
	}

	const masterSha256 = job.masterSha256;
	const dispatch = async (db: Database): Promise<SubmitOutcome> => {
		// A lock wait or signing may have spent the remaining budget. No POST was
		// attempted, so return this attempt while retaining the stamp and backoff.
		if (budget && !budget.canStart()) {
			await db
				.update(audiokitJobs)
				.set({ attempts: claim.attempts - 1 })
				.where(owned);
			return { status: 'skipped' };
		}

		// Submit to AudioKit
		let audiokitJob: Job;
		try {
			audiokitJob = await audiokit.submit(
				{
					job_id: job.id,
					...(authorization ? { authorization } : {}),
					operation,
					input: {
						url: inputUrl,
						sha256: masterSha256,
						filename: job.masterFileName
					},
					params: job.params as Record<string, unknown> | null | undefined,
					outputs: Object.keys(outputsMap).length > 0 ? outputsMap : undefined,
					webhook: { url: webhookUrl }
				},
				budget?.signal
			);
		} catch (err) {
			const message =
				err instanceof AudioProviderError && Object.hasOwn(PLAN_REFUSALS, err.code)
					? PLAN_REFUSALS[err.code]
					: undefined;
			if (!message) throw err;
			const code = (err as AudioProviderError).code;
			const now = new Date();
			// Machine write: the terminal status change and its audit row together (decision 0014).
			await db.transaction(async (tx) => {
				const [updated] = await tx
					.update(audiokitJobs)
					.set({
						status: 'failed',
						error: { code, message },
						finishedAt: now
					})
					.where(owned)
					.returning({ id: audiokitJobs.id });
				if (!updated) throw new Error('AudioKit attempt superseded');
				await recordSystemAudit(tx, {
					orgId: job.orgId,
					entity: 'audiokit_job',
					entityId: job.id,
					action: 'refused',
					after: { status: 'failed', code }
				});
			});
			return { status: 'failed', code };
		}

		// Store provider_job_id and mark as submitted, with an audit entry (decision 0014).
		await db.transaction(async (tx) => {
			const [updated] = await tx
				.update(audiokitJobs)
				.set({
					providerJobId: audiokitJob.provider_job_id,
					status: 'submitted',
					submittedAt: new Date()
				})
				.where(owned)
				.returning({ id: audiokitJobs.id });
			if (!updated) throw new Error('AudioKit attempt superseded');
			await recordSystemAudit(tx, {
				orgId: job.orgId,
				entity: 'audiokit_job',
				entityId: job.id,
				action: 'submit',
				after: { status: 'submitted', provider_job_id: audiokitJob.provider_job_id }
			});
		});
		return { status: 'submitted' };
	};
	if (!authorization) return dispatch(db);
	// Keep the grant locks through the bounded POST and the provider id write.
	// A withdrawal waiting on us can then cancel the exact remote job.
	return db.transaction(async (tx) => {
		const valid = (await tx.execute(sql`
			select d.id from authorization_decisions d
			where d.id=${authorization.decision_id}::uuid and d.allowed
			and d.org_id=${job.orgId}::uuid and d.recording_id=${job.recordingId}::uuid
			and d.actor_kind='user' and d.actor_id=${job.requestedBy}
			and d.purpose=${authorization.purpose}::processing_purpose
			and d.basis->'withdrawn'='false'::jsonb
			and (jsonb_array_length(d.basis->'consents')>0
				or (d.purpose in ('stem_separation','mastering') and d.basis->'label_share'='100'::jsonb))
			and d.basis=app.processing_basis(d.org_id,d.recording_id,d.purpose)
		`)) as unknown as { id: string }[];
		const [current] = await tx
			.select({ id: audiokitJobs.id })
			.from(audiokitJobs)
			.where(
				and(
					owned,
					eq(audiokitJobs.authorizationId, authorization.decision_id),
					eq(audiokitJobs.operation, operation),
					eq(audiokitJobs.clientId, clientId)
				)
			)
			.for('update');
		if (!current) return { status: 'skipped' } as const;
		if (!valid.length) {
			await tx
				.update(audiokitJobs)
				.set({
					status: 'canceled',
					finishedAt: new Date(),
					error: { code: 'authorization_invalid' }
				})
				.where(owned);
			await recordSystemAudit(tx, {
				orgId: job.orgId,
				entity: 'audiokit_job',
				entityId: job.id,
				action: 'authorization_invalid',
				after: { status: 'canceled' }
			});
			return { status: 'skipped' } as const;
		}
		return dispatch(tx);
	});
}

export function webhookUrlFor(base: string, clientId: string) {
	return new URL('/api/audiokit/webhook/' + clientId, base).toString();
}

/**
 * List jobs for a recording, newest first.
 */
export function listJobs(db: Database, orgId: string, recordingId: string) {
	return db
		.select({
			id: audiokitJobs.id,
			operation: audiokitJobs.operation,
			status: audiokitJobs.status,
			providerJobId: audiokitJobs.providerJobId,
			requestedAt: audiokitJobs.requestedAt,
			submittedAt: audiokitJobs.submittedAt,
			finishedAt: audiokitJobs.finishedAt,
			result: audiokitJobs.result,
			error: audiokitJobs.error
		})
		.from(audiokitJobs)
		.where(and(eq(audiokitJobs.orgId, orgId), eq(audiokitJobs.recordingId, recordingId)))
		.orderBy(desc(audiokitJobs.requestedAt));
}

/**
 * Reconciliation: poll AudioKit for jobs that have been submitted but haven't finished.
 * Called periodically to catch missed webhooks. Polls jobs that have been submitted for more
 * than 5 minutes without a webhook.
 */
export async function reconcileJobs(
	db: Database,
	providers: Pick<ReturnType<typeof providerResolver>, 'forClient'>
): Promise<{ checked: number; updated: number }> {
	// Find jobs that are submitted but not finished, and were submitted >5 minutes ago.
	// Newer jobs still have time to receive their webhook without a poll (EPSILON-67).
	const fiveMinutesAgo = new Date(Date.now() - 5 * 60 * 1000);

	// No `.for('update')`: the lock would be released before the AudioKit call below,
	// and each job's terminal update is idempotent, so a plain read is enough.
	const jobs = await db
		.select({
			id: audiokitJobs.id,
			providerJobId: audiokitJobs.providerJobId,
			status: audiokitJobs.status,
			orgId: audiokitJobs.orgId,
			clientId: audiokitJobs.clientId,
			operation: audiokitJobs.operation
		})
		.from(audiokitJobs)
		.where(
			or(
				and(eq(audiokitJobs.status, 'submitted'), lte(audiokitJobs.submittedAt, fiveMinutesAgo)),
				pendingWithdrawal
			)
		);

	let checked = 0;
	let updated = 0;

	for (const job of jobs) {
		if (!job.providerJobId) continue;

		try {
			// Poll with the key of the client the job was submitted under. A revoked client's key is
			// gone (and would answer 401), so its jobs are left alone rather than retried in a loop.
			const audiokit = await providers.forClient(job.orgId, job.clientId);
			if (!audiokit) continue;
			checked++;
			// Poll AudioKit for the current job status
			const audiokitJob = await audiokit.status(job.providerJobId);

			if (job.status === 'canceled') {
				// An error payload alone is never authority to cancel an arbitrary provider id.
				const matches = (remote: Job) =>
					remote.job_id === job.id &&
					remote.provider_job_id === job.providerJobId &&
					remote.operation === job.operation;
				if (!matches(audiokitJob)) continue;
				const terminal = (remote: Job) =>
					['succeeded', 'refused', 'failed', 'canceled'].includes(remote.status);
				const result = terminal(audiokitJob)
					? audiokitJob
					: await audiokit.cancel(job.providerJobId);
				if (!matches(result) || !terminal(result)) continue;
				await db.transaction(async (tx) => {
					const [changed] = await tx
						.update(audiokitJobs)
						.set({ error: { code: 'consent_withdrawn', cancelPending: false } })
						.where(and(eq(audiokitJobs.id, job.id), pendingWithdrawal))
						.returning({ id: audiokitJobs.id });
					if (!changed) return;
					await recordSystemAudit(tx, {
						orgId: job.orgId,
						entity: 'audiokit_job',
						entityId: job.id,
						action: 'withdrawal_reconciled',
						after: { providerStatus: result.status }
					});
					updated++;
				});
				continue;
			}
			// A `refused` job never ran (AudioKit billing refused its credits): it's recorded as
			// failed. `awaiting_credit` is still in flight, like `queued`, so it's polled again.
			const refused = audiokitJob.status === 'refused';

			const status = refused
				? ('failed' as const)
				: audiokitJob.status === 'succeeded' ||
					  audiokitJob.status === 'failed' ||
					  audiokitJob.status === 'canceled'
					? audiokitJob.status
					: null;

			// If the job is finished, update our database
			if (status) {
				const now = new Date();
				// Audit the machine write in the same transaction (decision 0014).
				await db.transaction(async (tx) => {
					const [changed] = await tx
						.update(audiokitJobs)
						.set({
							status,
							result: audiokitJob.result ?? null,
							error:
								audiokitJob.error ??
								(refused ? { code: 'refused', message: 'AudioKit refused the job.' } : null),
							provenance: audiokitJob.provenance ?? null,
							// A refusal keeps AudioKit's own time; the others are stamped when seen here.
							finishedAt:
								refused && audiokitJob.finished_at ? new Date(audiokitJob.finished_at) : now
						})
						.where(and(eq(audiokitJobs.id, job.id), eq(audiokitJobs.status, 'submitted')))
						.returning({ id: audiokitJobs.id });
					if (!changed) return;
					updated++;
					await recordSystemAudit(tx, {
						orgId: job.orgId,
						entity: 'audiokit_job',
						entityId: job.id,
						action: 'reconcile',
						after: { status }
					});
				});
			}
		} catch {
			// Log but don't fail the reconciliation for a single job
			console.error(`Failed to reconcile job ${job.id}`);
		}
	}

	return { checked, updated };
}
