import { randomBytes, randomUUID } from 'node:crypto';
import { and, eq } from 'drizzle-orm';
import { beforeAll, describe, expect, it } from 'vitest';
import { AudioProviderError, type AudioProvider } from './audio/provider';
import { parseKeyRing, seal } from './audiokit-credentials';
import { providerResolver } from './audiokit-clients';
import {
	dueQueuedJobs,
	reconcileJobs,
	JobError,
	NO_READY_MASTER,
	queueJobForLatestMaster,
	submitQueuedJob
} from './audiokit-jobs';
import {
	audiokitLabelClients,
	labels,
	parties,
	rightsShares,
	credits,
	consents,
	audiokitJobs,
	auditLog,
	masters,
	memberships,
	orgs,
	recordings
} from './db/schema';
import { revokeConsent } from './rights';
import { asUser } from './db/scoped';
import { createR2Storage } from './storage/r2';
import { createTestDb } from './test-db';

/**
 * EPSILON-145: Run / Re-run writes the queued job (and its audit row) under RLS and returns; the
 * per-minute worker is what picks the job up and submits it to AudioKit.
 */

const manager = '00000000-0000-7000-8000-0000000145a1';
const viewer = '00000000-0000-7000-8000-0000000145a2';
const outsider = '00000000-0000-7000-8000-0000000145b1';

describe('queueing analysis from the recording page', () => {
	let db: Awaited<ReturnType<typeof createTestDb>>['db'];
	let orgId: string;
	let otherOrg: string;
	let recordingId: string;
	let bare: string;
	let older: string;
	let newest: string;

	const credentialsKey = 'test:' + randomBytes(32).toString('base64');
	const ctx = (userId = manager, role: 'catalog_manager' | 'viewer' = 'catalog_manager') => ({
		orgId,
		role,
		actor: { id: userId, kind: 'user' as const }
	});

	async function addMaster(recording: string, status: 'ready' | 'pending', createdAt: Date) {
		const id = randomUUID();
		await db.insert(masters).values({
			id,
			orgId,
			recordingId: recording,
			objectKey: `orgs/${orgId}/recordings/${recording}/masters/${id}.wav`,
			sizeBytes: 10,
			sha256: status === 'ready' ? 'a'.repeat(64) : null,
			fileName: 'invented.wav',
			status,
			createdAt,
			completedAt: status === 'ready' ? createdAt : null,
			uploadedBy: manager
		});
		return id;
	}

	async function addRecording(org: string, title: string) {
		const isrc = `XX${randomBytes(2).toString('hex').toUpperCase().slice(0, 3)}2614${title.length}`
			.padEnd(12, '5')
			.slice(0, 12);
		const [rec] = await db.insert(recordings).values({ orgId: org, isrc, title }).returning();
		return rec.id;
	}

	beforeAll(async () => {
		({ db } = await createTestDb());
		[{ id: orgId }] = await db.insert(orgs).values({ name: 'Label 145', slug: 'l145' }).returning();
		[{ id: otherOrg }] = await db
			.insert(orgs)
			.values({ name: 'Other 145', slug: 'o145' })
			.returning();
		await db.insert(memberships).values([
			{ orgId, userId: manager, role: 'catalog_manager' },
			{ orgId, userId: viewer, role: 'viewer' },
			{ orgId: otherOrg, userId: outsider, role: 'owner' }
		]);
		const clientId = randomUUID();
		const ring = parseKeyRing(credentialsKey);
		await db.insert(audiokitLabelClients).values({
			orgId,
			clientId,
			status: 'active',
			syncState: 'synced',
			apiKeySealed: seal(ring, 'test-key', { orgId, clientId, field: 'api_key' }),
			webhookSecretSealed: seal(ring, 'test-secret', { orgId, clientId, field: 'webhook_secret' })
		});
		recordingId = await addRecording(orgId, 'Invented');
		await allowStems(recordingId);
		bare = await addRecording(orgId, 'No master yet');
		older = await addMaster(recordingId, 'ready', new Date(Date.now() - 60_000));
		newest = await addMaster(recordingId, 'ready', new Date(Date.now() - 1_000));
		await addMaster(recordingId, 'pending', new Date()); // newer, but not ready
		await addMaster(bare, 'pending', new Date());
	});

	it('writes a queued job on the newest ready master, with its audit row, as the member', async () => {
		const result = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'loudness' })
		);
		expect(result).toMatchObject({ status: 'queued', operation: 'loudness' });

		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, result.jobId));
		expect(job).toMatchObject({
			orgId,
			recordingId,
			masterId: newest,
			operation: 'loudness',
			params: null,
			status: 'queued',
			requestedBy: manager,
			attempts: 0,
			providerJobId: null,
			submittedAt: null
		});
		expect(job.masterId).not.toBe(older);

		const audits = await db
			.select({ action: auditLog.action, actorId: auditLog.actorId, after: auditLog.after })
			.from(auditLog)
			.where(and(eq(auditLog.entity, 'audiokit_job'), eq(auditLog.entityId, result.jobId)));
		expect(audits).toEqual([
			{ action: 'queue', actorId: manager, after: { operation: 'loudness', status: 'queued' } }
		]);
	});

	async function allowStems(rec: string) {
		const [artist] = await db
			.insert(parties)
			.values({ orgId, displayName: 'Test artist', matchKey: randomUUID() })
			.returning();
		const [label] = await db.insert(labels).values({ orgId, name: randomUUID() }).returning();
		await db
			.insert(credits)
			.values({ orgId, recordingId: rec, partyId: artist.id, role: 'main', source: 'test' });
		await db
			.insert(rightsShares)
			.values({ orgId, recordingId: rec, holderLabelId: label.id, right: 'master', share: '100' });
		const [grant] = await db
			.insert(consents)
			.values({ orgId, partyId: artist.id, purpose: 'stem_separation', grantedOn: '2020-01-01' })
			.returning();
		return grant;
	}
	it('stores validated params', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, {
				operation: 'stems',
				params: { model: 'htdemucs_ft' }
			})
		);
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		expect(job.params).toEqual({ model: 'htdemucs_ft' });
	});

	it('refuses a recording with no ready master, and one from another org, writing nothing', async () => {
		const before = (await db.select({ id: audiokitJobs.id }).from(audiokitJobs)).length;
		for (const [user, c, rec] of [
			[manager, ctx(), bare],
			[manager, ctx(), randomUUID()],
			// The outsider names this org's recording but is not a member: RLS hides the master.
			[outsider, { ...ctx(outsider), role: 'catalog_manager' as const }, recordingId]
		] as const) {
			await expect(
				asUser(db, user, (tx) => queueJobForLatestMaster(tx, c, rec, { operation: 'loudness' }))
			).rejects.toMatchObject({ status: 409, message: NO_READY_MASTER });
		}
		expect((await db.select({ id: audiokitJobs.id }).from(audiokitJobs)).length).toBe(before);
	});

	it('refuses a viewer and a bad request before touching the database', async () => {
		await expect(
			asUser(db, viewer, (tx) =>
				queueJobForLatestMaster(tx, ctx(viewer, 'viewer'), recordingId, { operation: 'loudness' })
			)
		).rejects.toBeInstanceOf(JobError);
		await expect(
			asUser(db, manager, (tx) =>
				queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'not-an-op' })
			)
		).rejects.toMatchObject({ status: 400 });
	});

	it('is picked up and submitted by the worker', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'probe' })
		);

		const due = await dueQueuedJobs(db, new Date(), 60_000, 100);
		expect(due.map((j) => j.id)).toContain(jobId);

		const submitted: { job_id: string; input: { url: string } }[] = [];
		const providerJobId = randomUUID();
		const provider = {
			submit: async (req: { job_id: string; input: { url: string } }) => {
				submitted.push(req);
				return { provider_job_id: providerJobId };
			}
		} as unknown as AudioProvider;
		const providers = providerResolver(
			db,
			{
				baseUrl: 'https://api.example',
				credentialsKey
			},
			() => provider
		);
		const storage = {
			presignGet: async (key: string) => `https://r2.example/get/${key}`,
			presignPut: async (key: string) => `https://r2.example/put/${key}`
		};
		await submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x');

		expect(submitted.map((s) => s.job_id)).toEqual([jobId]);
		expect(submitted[0].input.url).toContain(`/masters/${newest}.wav`);
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		expect(job).toMatchObject({ status: 'submitted', providerJobId, attempts: 1 });
		expect((await dueQueuedJobs(db, new Date(), 60_000, 100)).map((j) => j.id)).not.toContain(
			jobId
		);
	});

	// A-31: the output URL is signed with the create-once header, so storage refuses a PUT without
	// it. The output target must carry every header the signature covers (other than `host`).
	it('sends the headers each output URL is signed with', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'preview' })
		);
		const submitted: {
			outputs?: Record<string, { url: string; headers?: Record<string, string> }>;
		}[] = [];
		const provider = {
			submit: async (req: (typeof submitted)[number]) => {
				submitted.push(req);
				return { provider_job_id: randomUUID() };
			}
		} as unknown as AudioProvider;
		const providers = providerResolver(
			db,
			{
				baseUrl: 'https://api.example',
				credentialsKey
			},
			() => provider
		);
		// Real presigning (no network): the signed header list comes from the real signer.
		const real = createR2Storage({
			accountId: 'acct',
			accessKeyId: 'AKIATEST',
			secretAccessKey: 'secret',
			bucket: 'bucket'
		});
		await submitQueuedJob(db, real, providers, jobId, 'https://labelkit.example/x');

		const outputs = Object.values(submitted[0].outputs ?? {});
		expect(outputs.length).toBeGreaterThan(0);
		for (const target of outputs) {
			const signed = (new URL(target.url).searchParams.get('X-Amz-SignedHeaders') ?? '')
				.split(';')
				.filter((h) => h !== 'host');
			expect(signed).toContain('if-none-match');
			const sent = Object.fromEntries(
				Object.entries(target.headers ?? {}).map(([k, v]) => [k.toLowerCase(), v])
			);
			for (const name of signed) expect(sent).toHaveProperty(name);
			expect(sent['if-none-match']).toBe('*');
		}
	});

	it('leaves a recently tried job for the next run', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'waveform' })
		);
		const now = new Date();
		await db
			.update(audiokitJobs)
			.set({ attempts: 1, lastAttemptAt: new Date(now.getTime() - 10_000) })
			.where(eq(audiokitJobs.id, jobId));
		expect((await dueQueuedJobs(db, now, 60_000, 100)).map((j) => j.id)).not.toContain(jobId);
		expect(
			(await dueQueuedJobs(db, new Date(now.getTime() + 60_000), 60_000, 100)).map((j) => j.id)
		).toContain(jobId);
	});
	// A-11: AudioKit checks every job against the client's plan. Labels' own clients are
	// unlimited, so this is defensive: a refusal fails that job once, with a clear reason.
	const refusingProviders = (error: Error) => {
		const calls: string[] = [];
		const provider = {
			submit: async (req: { job_id: string }) => {
				calls.push(req.job_id);
				throw error;
			}
		} as unknown as AudioProvider;
		const providers = providerResolver(
			db,
			{
				baseUrl: 'https://api.example',
				credentialsKey
			},
			() => provider
		);
		return { calls, providers };
	};
	const storage = {
		presignGet: async (key: string) => `https://r2.example/get/${key}`,
		presignPut: async (key: string) => `https://r2.example/put/${key}`
	};

	async function gatedFixture() {
		const rec = await addRecording(orgId, randomUUID());
		await addMaster(rec, 'ready', new Date());
		const queue = () =>
			asUser(db, manager, (tx) => queueJobForLatestMaster(tx, ctx(), rec, { operation: 'stems' }));
		await expect(queue()).rejects.toMatchObject({ status: 403 });
		const grant = await allowStems(rec);
		const admin = randomUUID();
		await db.insert(memberships).values({ orgId, userId: admin, role: 'rights_admin' });
		const revoke = () =>
			asUser(db, admin, (tx) =>
				revokeConsent(tx, { orgId, actor: { kind: 'user', id: admin } }, grant.id)
			);
		return { queue, revoke, grant, rec };
	}

	it('preserves the full ownership basis and prevents old workers from claiming gated work', async () => {
		const rec = await addRecording(orgId, 'Fully controlled');
		await addMaster(rec, 'ready', new Date());
		const [label] = await db.insert(labels).values({ orgId, name: randomUUID() }).returning();
		await db
			.insert(rightsShares)
			.values({ orgId, recordingId: rec, holderLabelId: label.id, right: 'master', share: '100' });
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), rec, { operation: 'stems' })
		);
		const legacyClaim = await db
			.update(audiokitJobs)
			.set({ attempts: 1, lastAttemptAt: new Date() })
			.where(eq(audiokitJobs.id, jobId))
			.returning();
		expect(legacyClaim).toEqual([]);
		const { calls, providers } = refusingProviders(new Error('mock POST'));
		await expect(
			submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x')
		).rejects.toThrow('mock POST');
		expect(calls).toEqual([jobId]);
	});

	it('cancels a pre-upgrade retry without inventing a decision or contacting storage', async () => {
		const [job] = await db
			.insert(audiokitJobs)
			.values({
				orgId,
				recordingId,
				masterId: newest,
				operation: 'stems',
				requestedBy: manager,
				attempts: 1
			})
			.returning();
		const { calls, providers } = refusingProviders(new Error('unexpected POST'));
		expect(
			await submitQueuedJob(db, {} as never, providers, job.id, 'https://labelkit.example/x')
		).toEqual({ status: 'skipped' });
		expect(calls).toEqual([]);
		const [after] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, job.id));
		expect(after).toMatchObject({
			status: 'canceled',
			authorizationId: null,
			error: { code: 'authorization_invalid' }
		});
	});

	it('withdrawal during signing blocks the POST, cancels queued jobs and prevents reuse', async () => {
		const { queue, revoke } = await gatedFixture();
		const { jobId } = await queue();
		const { calls, providers } = refusingProviders(new Error('unexpected POST'));
		const sign = {
			...storage,
			presignGet: async (key: string) => {
				await revoke();
				return storage.presignGet(key);
			}
		};
		expect(
			await submitQueuedJob(db, sign as never, providers, jobId, 'https://labelkit.example/x')
		).toEqual({ status: 'skipped' });
		expect(calls).toEqual([]);
		await expect(queue()).rejects.toMatchObject({ status: 403 });
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		expect(job.status).toBe('canceled');
		expect(job.authorizationId).toBeTruthy();
		expect(await revoke()).toEqual({ changed: false });
	});

	it('revalidates every retry against the original artist set', async () => {
		const { queue, rec } = await gatedFixture();
		const { jobId } = await queue();
		const { calls, providers } = refusingProviders(new Error('timeout'));
		const submit = (now: Date) =>
			submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x', now);
		await expect(submit(new Date())).rejects.toThrow('timeout');
		const [other] = await db
			.insert(parties)
			.values({ orgId, displayName: 'Another artist', matchKey: randomUUID() })
			.returning();
		await db.insert(credits).values({
			orgId,
			recordingId: rec,
			partyId: other.id,
			role: 'main',
			source: 'test',
			position: 1
		});
		expect(await submit(new Date(Date.now() + 61000))).toEqual({ status: 'skipped' });
		expect(calls).toEqual([jobId]);
	});

	it('sends only the scoped reference, cancels through the original client and retains audit history', async () => {
		const { queue, revoke } = await gatedFixture();
		const { jobId } = await queue();
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		const remote = {
			job_id: jobId,
			provider_job_id: randomUUID(),
			operation: 'stems',
			status: 'running'
		};
		const canceled: string[] = [];
		const provider = {
			submit: async (req: { authorization: unknown }) => {
				expect(req.authorization).toEqual({
					decision_id: job.authorizationId,
					purpose: 'stem_separation'
				});
				return remote;
			},
			status: async () => remote,
			cancel: async (id: string) => {
				canceled.push(id);
				return { ...remote, status: 'canceled' };
			}
		} as unknown as AudioProvider;
		const providers = providerResolver(
			db,
			{ baseUrl: 'https://api.example', credentialsKey },
			() => provider
		);
		await submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x');
		await revoke();
		await reconcileJobs(db, providers);
		await reconcileJobs(db, providers);
		expect(canceled).toEqual([remote.provider_job_id]);
		const history = await db.select().from(auditLog).where(eq(auditLog.entityId, jobId));
		expect(history.map((row) => row.action).sort()).toEqual([
			'consent_withdrawn',
			'queue',
			'submit',
			'withdrawal_reconciled'
		]);
	});

	it.each([
		['job_allowance_exhausted', 'probe', 'job allowance'],
		['stem_allowance_exhausted', 'stems', 'stem allowance'],
		['no_active_plan', 'probe', 'no active plan'],
		['insufficient_credits', 'probe', 'prepaid credits']
	] as const)(
		'fails a job AudioKit refuses with %s, without retrying it',
		async (code, op, says) => {
			const { jobId } = await asUser(db, manager, (tx) =>
				queueJobForLatestMaster(tx, ctx(), recordingId, { operation: op })
			);
			const { calls, providers } = refusingProviders(new AudioProviderError(code, 'over plan'));

			expect(
				await submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x')
			).toEqual({ status: 'failed', code });

			expect(calls).toEqual([jobId]);
			const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
			expect(job).toMatchObject({ status: 'failed', attempts: 1, providerJobId: null });
			expect(job.finishedAt).not.toBeNull();
			expect(job.error).toMatchObject({ code, message: expect.stringContaining(says) });
			const audits = await db
				.select({ action: auditLog.action, after: auditLog.after })
				.from(auditLog)
				.where(and(eq(auditLog.entity, 'audiokit_job'), eq(auditLog.entityId, jobId)));
			expect(audits).toContainEqual({ action: 'refused', after: { status: 'failed', code } });
			// No longer queued, so the worker never picks it up again.
			const later = new Date(Date.now() + 3_600_000);
			expect((await dueQueuedJobs(db, later, 60_000, 100)).map((j) => j.id)).not.toContain(jobId);
		}
	);

	it('leaves a job queued for retry on other AudioKit errors', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'probe' })
		);
		let now = Date.now();
		for (const code of ['entitlement_unavailable', 'unavailable', 'constructor']) {
			const { providers } = refusingProviders(new AudioProviderError(code));
			await expect(
				submitQueuedJob(
					db,
					storage as never,
					providers,
					jobId,
					'https://labelkit.example/x',
					new Date(now)
				)
			).rejects.toMatchObject({ code });
			now += 60_000;
		}
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		expect(job.status).toBe('queued');
	});

	it('returns an unsent last attempt if signing consumes the batch budget', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'probe' })
		);
		await db.update(audiokitJobs).set({ attempts: 4 }).where(eq(audiokitJobs.id, jobId));
		const { calls, providers } = refusingProviders(new AudioProviderError('rate_limited'));
		const controller = new AbortController();
		const slow = {
			presignGet: async (key: string) => {
				controller.abort();
				return storage.presignGet(key);
			}
		};
		const now = new Date();
		const url = 'https://labelkit.example/x';
		expect(
			await submitQueuedJob(db, slow as never, providers, jobId, url, now, {
				signal: controller.signal,
				canStart: () => !controller.signal.aborted
			})
		).toEqual({ status: 'skipped' });
		expect(calls).toEqual([]);
		const [job] = await db.select().from(audiokitJobs).where(eq(audiokitJobs.id, jobId));
		expect(job).toMatchObject({ attempts: 4, status: 'queued', providerJobId: null });
		await expect(
			submitQueuedJob(db, storage as never, providers, jobId, url, new Date(now.getTime() + 60_000))
		).rejects.toMatchObject({ code: 'rate_limited' });
		expect(calls).toEqual([jobId]);
	});

	it('does not send a sixth attempt even when a worker has a stale queue snapshot', async () => {
		const { jobId } = await asUser(db, manager, (tx) =>
			queueJobForLatestMaster(tx, ctx(), recordingId, { operation: 'probe' })
		);
		await db.update(audiokitJobs).set({ attempts: 4 }).where(eq(audiokitJobs.id, jobId));
		const { calls, providers } = refusingProviders(new AudioProviderError('rate_limited'));
		const submit = (now: Date) =>
			submitQueuedJob(db, storage as never, providers, jobId, 'https://labelkit.example/x', now);
		await expect(submit(new Date())).rejects.toMatchObject({ code: 'rate_limited' });
		expect(await submit(new Date(Date.now() + 60_000))).toEqual({ status: 'skipped' });
		expect(calls).toEqual([jobId]);
	});
});
