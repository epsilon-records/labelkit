import { and, eq } from 'drizzle-orm';
import { expect, it, vi } from 'vitest';
import { getRecording } from '#lib/server/catalog.js';
import { audiokitJobs, masters, memberships, orgs, recordings } from '#lib/server/db/schema.js';
import { scopedTo } from '#lib/server/db/scoped.js';
import { uuidv7 } from '#lib/server/db/uuidv7.js';
import { listMasters, masterKey } from '#lib/server/masters.js';
import { type Membership, pickMembership } from '#lib/server/org.js';
import { createTestDb } from '#lib/server/test-db.js';
import { GET as preview } from '../recordings/[id]/analysis/audio/+server';
import { POST } from './+server';
import { GET } from './export/masters/[masterId]/+server';

const presignGet = vi.fn(async () => 'https://storage.example.test/signed');
vi.mock('#lib/server/storage/env.js', () => ({ masterStorage: () => ({ presignGet }) }));

function switchLabel(rows: Membership[], orgId: string, set: ReturnType<typeof vi.fn>) {
	return POST({
		request: new Request('https://example.test/org', {
			method: 'POST',
			body: new URLSearchParams({ orgId })
		}),
		locals: { memberships: rows },
		cookies: { set }
	} as never);
}

it('only writes the ERMS cookie for a current membership and switches roles with labels', async () => {
	const rows: Membership[] = [
		{ orgId: uuidv7(), orgName: 'A', role: 'owner' },
		{ orgId: uuidv7(), orgName: 'B', role: 'viewer' }
	];
	const set = vi.fn();
	await expect(switchLabel(rows, rows[1].orgId, set)).rejects.toMatchObject({
		status: 303,
		location: '/'
	});
	expect(set).toHaveBeenCalledWith(
		'erms_org',
		rows[1].orgId,
		expect.objectContaining({ path: '/', httpOnly: true, sameSite: 'lax' })
	);
	const cookie = set.mock.calls[0][1];
	expect(pickMembership(rows, cookie)).toEqual(rows[1]);

	const remaining = rows.slice(0, 1);
	set.mockClear();
	await expect(switchLabel(remaining, cookie, set)).rejects.toMatchObject({ status: 403 });
	expect(set).not.toHaveBeenCalled();
	expect(pickMembership(remaining, cookie)).toEqual(rows[0]);
});

it('isolates recordings and signed exports across switches, pinned sessions and removal', async () => {
	const { db } = await createTestDb();
	const userId = uuidv7();
	const run = scopedTo(db, userId);
	async function seed(slug: string) {
		const [org] = await db.insert(orgs).values({ slug, name: slug }).returning();
		const orgId = org.id;
		await db.insert(memberships).values({ orgId, userId, role: 'owner' });
		const [recording] = await db
			.insert(recordings)
			.values({ orgId, isrc: 'GBABC2600001', title: slug })
			.returning();
		const id = uuidv7();
		const objectKey = masterKey(orgId, recording.id, id);
		await db.insert(masters).values({
			id,
			orgId,
			recordingId: recording.id,
			objectKey,
			fileName: 'master.wav',
			sizeBytes: 1024,
			uploadedBy: userId,
			status: 'ready',
			completedAt: new Date(),
			sha256: 'a'.repeat(64)
		});
		const jobId = uuidv7();
		await db.insert(audiokitJobs).values({
			id: jobId,
			orgId,
			recordingId: recording.id,
			masterId: id,
			operation: 'preview',
			status: 'succeeded',
			requestedBy: userId,
			providerJobId: uuidv7(),
			submittedAt: new Date(),
			finishedAt: new Date(),
			result: {}
		});
		return { orgId, recording, id, objectKey, jobId };
	}
	const a = await seed('label-a');
	const b = await seed('label-b');
	const readMemberships = () =>
		run((tx) =>
			tx
				.select({ orgId: memberships.orgId, role: memberships.role, orgName: orgs.name })
				.from(memberships)
				.innerJoin(orgs, eq(orgs.id, memberships.orgId))
				.where(eq(memberships.userId, userId))
		);
	const rows = await readMemberships();
	expect(rows).toHaveLength(2);
	const download = (membership: Membership | null, masterId: string) =>
		GET({ locals: { membership, db: run }, params: { masterId } } as never);

	const play = (membership: Membership | null, id: string) =>
		preview({ locals: { membership, db: run }, params: { id } } as never);
	const signedRedirect = { status: 302, location: 'https://storage.example.test/signed' };

	// Standard sessions can see both labels under RLS. The selected label must still constrain each read.
	for (const [active, other] of [
		[a, b],
		[b, a]
	]) {
		const selected = pickMembership(rows, active.orgId);
		expect(selected?.orgId).toBe(active.orgId);
		expect(await run((tx) => getRecording(tx, active.orgId, active.recording.id))).toMatchObject({
			recording: active.recording
		});
		expect(await run((tx) => getRecording(tx, active.orgId, other.recording.id))).toBeNull();
		expect(await run((tx) => listMasters(tx, active.orgId, other.recording.id))).toEqual([]);
		presignGet.mockClear();
		await expect(download(selected, other.id)).rejects.toMatchObject({ status: 404 });
		await expect(play(selected, other.recording.id)).rejects.toMatchObject({ status: 404 });
		expect(presignGet).not.toHaveBeenCalled();
		await expect(download(selected, active.id)).rejects.toMatchObject(signedRedirect);
		expect(presignGet).toHaveBeenCalledWith(active.objectKey, 900);
		await expect(play(selected, active.recording.id)).rejects.toMatchObject(signedRedirect);
		expect(presignGet).toHaveBeenCalledWith(
			`orgs/${active.orgId}/recordings/${active.recording.id}/audiokit/${active.jobId}/audio`,
			900
		);
	}

	// No application filters here. RLS alone must hide the other label.
	async function onlyA(scope: typeof run) {
		for (const table of [recordings, masters]) {
			expect(await scope((tx) => tx.select({ orgId: table.orgId }).from(table))).toEqual([
				{ orgId: a.orgId }
			]);
		}
		expect(
			await scope((tx) =>
				tx
					.update(recordings)
					.set({ title: 'denied' })
					.where(eq(recordings.id, b.recording.id))
					.returning()
			)
		).toEqual([]);
	}
	await onlyA(scopedTo(db, userId, { pinOrgId: a.orgId }));
	// Leave B with another owner before removing the shared user.
	await db.insert(memberships).values({ orgId: b.orgId, userId: uuidv7(), role: 'owner' });
	await db
		.delete(memberships)
		.where(and(eq(memberships.orgId, b.orgId), eq(memberships.userId, userId)));
	expect(pickMembership(await readMemberships(), b.orgId)?.orgId).toBe(a.orgId);
	await onlyA(run);
	presignGet.mockClear();
	await expect(download(pickMembership(rows, b.orgId), b.id)).rejects.toMatchObject({
		status: 404
	});
	expect(presignGet).not.toHaveBeenCalled();
});
