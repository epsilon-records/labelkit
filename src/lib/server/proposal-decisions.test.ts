import { randomUUID } from 'node:crypto';
import { and, eq } from 'drizzle-orm';
import { expect, it } from 'vitest';
import { createTestDb } from './test-db';
import { scopedTo } from './db/scoped';
import { auditLog, labels, memberships, orgs, proposedChanges, releases } from './db/schema';
import { decideProposal, listProposals, proposeReleaseTitle } from './proposals';

async function fixture() {
	const { db } = await createTestDb();
	const [org, other] = await db
		.insert(orgs)
		.values([
			{ name: 'A', slug: 'a' },
			{ name: 'B', slug: 'b' }
		])
		.returning();
	const orgId = org.id;
	const actor = { kind: 'user' as const, id: randomUUID() };
	const agent = { kind: 'agent' as const, id: randomUUID() };
	await db.insert(memberships).values([
		{ orgId, userId: randomUUID(), role: 'owner' },
		{ orgId, userId: actor.id, role: 'catalog_manager' },
		{ orgId, userId: agent.id, role: 'agent' },
		{ orgId: other.id, userId: actor.id, role: 'owner' }
	]);
	const [label] = await db.insert(labels).values({ orgId, name: 'Fixture' }).returning();
	const [r] = await db
		.insert(releases)
		.values({ orgId, labelId: label.id, title: 'Before', type: 'single', upc: '000123450102' })
		.returning();
	const run = scopedTo(db, actor.id);
	const proposal = await scopedTo(
		db,
		agent.id
	)((tx) =>
		proposeReleaseTitle(tx, { orgId, actor: agent }, r.id, {
			title: ' After ',
			updatedAt: r.updatedAt.toISOString(),
			reason: 'Correction'
		})
	);
	const decide = (decision = 'accepted', org = orgId) =>
		run((tx) => decideProposal(tx, { orgId: org, actor }, proposal.id, decision));
	const read = async () => (await db.select().from(releases))[0].title;
	return { db, orgId, other, actor, agent, run, proposal, decide, read };
}
it('holds agent titles for explicit approval and records both origins once under contention', async () => {
	const { db, orgId, actor, agent, run, proposal, decide, read } = await fixture();
	expect(await read()).toBe('Before');
	expect(await run((tx) => listProposals(tx, orgId))).toMatchObject([
		{
			supported: true,
			proposedBy: agent.id,
			changes: [{ field: 'title', before: 'Before', after: 'After' }]
		}
	]);
	const results = await Promise.allSettled([decide(), decide()]);
	expect(results.filter((x) => x.status === 'fulfilled')).toHaveLength(1);
	expect(await read()).toBe('After');
	await expect(decide('rejected')).rejects.toThrow();
	expect(await db.select().from(proposedChanges)).toMatchObject([
		{ status: 'accepted', decidedBy: actor.id, decidedAt: expect.any(Date) }
	]);
	const log = await db.select().from(auditLog);
	expect(log).toHaveLength(2);
	expect(log).toEqual(
		expect.arrayContaining([
			expect.objectContaining({ action: 'edit', actorId: actor.id, after: { title: 'After' } }),
			expect.objectContaining({
				action: 'accepted',
				entityId: proposal.id,
				actorId: actor.id,
				after: expect.objectContaining({ proposedBy: agent.id })
			})
		])
	);
});
it('refuses other labels, agents and revoked reviewers', async () => {
	const { db, orgId, other, actor, agent, proposal, decide, read } = await fixture();
	await expect(decide('accepted', other.id)).rejects.toThrow();
	await expect(
		scopedTo(
			db,
			agent.id
		)((tx) =>
			decideProposal(tx, { orgId, actor: { kind: 'user', id: agent.id } }, proposal.id, 'rejected')
		)
	).rejects.toThrow();
	await db
		.update(memberships)
		.set({ role: 'viewer' })
		.where(and(eq(memberships.userId, actor.id), eq(memberships.orgId, orgId)));
	await expect(decide()).rejects.toThrow();
	expect(await read()).toBe('Before');
	expect(await db.select().from(auditLog)).toHaveLength(0);
});
it('refuses stale titles even after a revert and allows rejection without an edit', async () => {
	const { db, decide, read } = await fixture();
	await db.update(releases).set({ title: 'Different' });
	await db.update(releases).set({ title: 'Before' });
	await expect(decide()).rejects.toThrow(/changed/);
	await decide('rejected');
	expect(await read()).toBe('Before');
	expect(await db.select().from(auditLog)).toMatchObject([{ action: 'rejected' }]);
});
it('refuses mixed payloads regardless of claimed risk', async () => {
	const { db, decide, read } = await fixture();
	await db.update(proposedChanges).set({ after: { title: 'After', releaseDate: '2030-01-01' } });
	await expect(decide()).rejects.toThrow(/cannot be applied/);
	expect(await read()).toBe('Before');
});

it('uses session identity and stored values through the release and inbox forms', async () => {
	const { actions: edit } = await import('../../routes/releases/[id]/edit/+page.server');
	const { actions: review } = await import('../../routes/inbox/+page.server');
	const { db, orgId, actor, run, read } = await fixture();
	const [r] = await db.select().from(releases);
	const event = (fields: Record<string, string>, role = 'catalog_manager') =>
		({
			request: new Request('http://localhost/', {
				method: 'POST',
				body: new URLSearchParams(fields)
			}),
			params: { id: r.id },
			locals: { db: run, user: actor, membership: { orgId, role } }
		}) as never;
	await expect(
		edit.propose(
			event({
				title: 'Reviewed',
				updatedAt: r.updatedAt.toISOString(),
				proposedBy: 'forged',
				before: 'forged'
			})
		)
	).rejects.toMatchObject({ status: 303, location: '/inbox' });
	const [row] = await db
		.select()
		.from(proposedChanges)
		.where(eq(proposedChanges.proposedBy, actor.id));
	expect(row.before).toEqual({ title: 'Before' });
	expect(await read()).toBe('Before');
	const fields = { id: row.id, decision: 'accepted', title: 'forged' };
	await expect(review.decide(event(fields, 'viewer'))).rejects.toMatchObject({ status: 403 });
	expect(await review.decide(event(fields))).toMatchObject({ ok: true });
	expect(await read()).toBe('Reviewed');
});

it('keeps an agent proposal pending if its author later has reviewer privileges', async () => {
	const { db, orgId, agent, proposal, read } = await fixture();
	await db
		.update(memberships)
		.set({ role: 'catalog_manager' })
		.where(eq(memberships.userId, agent.id));
	await expect(
		scopedTo(
			db,
			agent.id
		)((tx) =>
			decideProposal(tx, { orgId, actor: { kind: 'user', id: agent.id } }, proposal.id, 'accepted')
		)
	).rejects.toThrow('Proposal unavailable');
	expect(await read()).toBe('Before');
	expect((await db.select().from(proposedChanges))[0].status).toBe('pending');
});
