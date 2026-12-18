import { and, eq } from 'drizzle-orm';
import { finishWithdrawal, withdrawn } from './audiokit-withdrawal';
import { WebhookEvent } from './audio/contract';
import { SIGNATURE_HEADER, verify } from './audio/webhook';
import { recordSystemAudit, type Database } from './audit';
import { audiokitJobs, webhookEvents } from './db/schema';

export type WebhookScope = { kind: 'label'; clientId: string; orgId: string };

export type WebhookOutcome =
	| { status: 200; body: { received: true; duplicate?: true } }
	| { status: 400 | 404; message: string };

export { SIGNATURE_HEADER };

class Rejected {
	constructor(readonly outcome: WebhookOutcome) {}
}

export async function applyWebhook(
	db: Database,
	input: {
		rawBody: string;
		signature: string | null;
		secret: string;
		apiKey: string;
		scope: WebhookScope;
	}
): Promise<WebhookOutcome> {
	const result = verify(input.secret, input.rawBody, input.signature);
	if (!result.ok) return { status: 400, message: `Webhook rejected: ${result.reason}` };

	let json: unknown;
	try {
		json = JSON.parse(input.rawBody);
	} catch {
		return { status: 400, message: 'Webhook rejected: invalid_json' };
	}
	const parsed = WebhookEvent.safeParse(json);
	if (!parsed.success) return { status: 400, message: 'Invalid webhook event structure' };

	// Responses can be stored in tenant-visible results and errors.
	const payload = JSON.stringify(parsed.data);
	if (payload.includes(input.apiKey) || payload.includes(input.secret))
		return { status: 400, message: 'Invalid webhook event structure' };
	const validEvent = parsed.data;
	const { event_id, type: eventType } = validEvent;
	const { job_id: ermsJobId, provider_job_id, provenance, finished_at } = validEvent.data;
	// AudioKit's own finish time, not ERMS's receive time (EPSILON-71).
	const finishedAt = finished_at ? new Date(finished_at) : new Date();

	// The duplicate check, the job lookup and the update run in one transaction. The
	// `.for('update')` lock only holds inside a transaction, and a failure must not
	// leave the event_id recorded with the job un-updated: AudioKit would retry, hit
	// the duplicate check, and the result would be lost (EPSILON-66).
	try {
		return await db.transaction(async (tx): Promise<WebhookOutcome> => {
			const [job] = await tx
				.select({
					id: audiokitJobs.id,
					status: audiokitJobs.status,
					operation: audiokitJobs.operation,
					attempts: audiokitJobs.attempts,
					error: audiokitJobs.error,
					providerJobId: audiokitJobs.providerJobId,
					orgId: audiokitJobs.orgId,
					clientId: audiokitJobs.clientId
				})
				.from(audiokitJobs)
				.where(eq(audiokitJobs.id, ermsJobId))
				.for('update');

			if (!job || job.orgId !== input.scope.orgId || job.clientId !== input.scope.clientId)
				throw new Rejected({ status: 404, message: 'Job not found' });

			const [existingEvent] = await tx
				.select({ jobId: webhookEvents.jobId })
				.from(webhookEvents)
				.where(eq(webhookEvents.eventId, event_id));
			if (existingEvent && existingEvent.jobId !== job.id)
				throw new Rejected({ status: 404, message: 'Job not found' });
			if (existingEvent) return { status: 200, body: { received: true, duplicate: true } };

			// A signed terminal event can close a lost POST response without
			// dispatching again. Never import its result or reopen the local job.
			if (
				job.status === 'canceled' &&
				(job.error as { code?: string } | null)?.code === 'consent_withdrawn'
			) {
				if (
					job.operation !== validEvent.data.operation ||
					(job.providerJobId ? job.providerJobId !== provider_job_id : !job.attempts)
				)
					throw new Rejected({ status: 400, message: 'Withdrawn job mismatch' });
				if (!job.providerJobId) {
					// A missing binding cannot be recovered from contradictory evidence.
					const [bound] = await tx
						.select({ id: audiokitJobs.id })
						.from(audiokitJobs)
						.where(
							and(
								eq(audiokitJobs.clientId, input.scope.clientId),
								eq(audiokitJobs.providerJobId, provider_job_id)
							)
						)
						.limit(1);
					if (bound) throw new Rejected({ status: 400, message: 'Withdrawn job mismatch' });
				}
				const [proof] = await tx
					.select({ id: audiokitJobs.id })
					.from(audiokitJobs)
					.where(and(eq(audiokitJobs.id, job.id), withdrawn));
				if (!proof) throw new Rejected({ status: 404, message: 'Job not found' });
				await tx.insert(webhookEvents).values({ eventId: event_id, eventType, jobId: job.id });
				if (!job.providerJobId || (job.error as { cancelPending?: boolean }).cancelPending)
					await finishWithdrawal(tx, job, validEvent.data, 'webhook');
				return { status: 200, body: { received: true } };
			}
			if (job.providerJobId !== provider_job_id) {
				throw new Rejected({ status: 400, message: 'provider_job_id mismatch' });
			}

			await tx.insert(webhookEvents).values({ eventId: event_id, eventType, jobId: ermsJobId });

			// Record a late event for deduplication but never resurrect a withdrawn job.
			if (job.status === 'canceled') return { status: 200, body: { received: true } };
			switch (eventType) {
				case 'job.succeeded':
					await tx
						.update(audiokitJobs)
						.set({
							status: 'succeeded',
							result: validEvent.data.result,
							provenance: provenance ?? null,
							finishedAt
						})
						.where(eq(audiokitJobs.id, ermsJobId));
					break;
				case 'job.failed':
					await tx
						.update(audiokitJobs)
						.set({ status: 'failed', error: validEvent.data.error, finishedAt })
						.where(eq(audiokitJobs.id, ermsJobId));
					break;
				// A refused job never ran (AudioKit billing refused its credits): it's recorded as
				// failed, with AudioKit's error.
				case 'job.refused':
					await tx
						.update(audiokitJobs)
						.set({ status: 'failed', error: validEvent.data.error, finishedAt })
						.where(eq(audiokitJobs.id, ermsJobId));
					break;
				case 'job.canceled':
					await tx
						.update(audiokitJobs)
						.set({ status: 'canceled', finishedAt })
						.where(eq(audiokitJobs.id, ermsJobId));
					break;
			}

			// Audit the machine write in the same transaction (decision 0014).
			await recordSystemAudit(tx, {
				orgId: job.orgId,
				entity: 'audiokit_job',
				entityId: ermsJobId,
				action: 'webhook',
				after: { status: validEvent.data.status, event: eventType }
			});
			return { status: 200, body: { received: true } };
		});
	} catch (err) {
		if (err instanceof Rejected) return err.outcome;
		throw err;
	}
}
