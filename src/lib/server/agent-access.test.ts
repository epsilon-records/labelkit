import { expect, it } from 'vitest';
import { requireScope } from './guard';
import { SCOPES } from './rbac';
import { grantConsent, revokeConsent, createAgreement } from './rights';
import { approveCredit, updateRelease } from './catalog-edit';
import { queueAudioKitJob, queueJobForLatestMaster } from './audiokit-jobs';
import { createArtist } from './catalog-create';
import { startMasterUpload } from './masters';
import { decideProposal } from './proposals';

const ctx = {
	orgId: 'label',
	actor: { kind: 'agent' as const, id: 'agent' },
	role: 'owner' as const
};
const db = {} as never;

it('never treats an agent membership or API key as an interactive session', () => {
	const apiKey = {
		id: 'key',
		actorId: 'agent',
		scopes: ['catalog:read', 'catalog:write', 'processing:request']
	};
	for (const locals of [
		{ membership: { role: 'agent' } },
		{ membership: { role: 'agent' }, apiKey },
		{ membership: { role: 'owner' }, apiKey }
	]) {
		for (const scope of SCOPES)
			expect(() => requireScope(locals as unknown as App.Locals, scope)).toThrow(
				expect.objectContaining({ status: 403 })
			);
	}
});

it('rejects agent edits and approvals before database work even with a privileged runner', async () => {
	for (const attempt of [
		() => grantConsent(db, ctx, {}),
		() => revokeConsent(db, ctx, 'id'),
		() => createAgreement(db, ctx, {}),
		() => approveCredit(db, ctx, 'id'),
		() => updateRelease(db, ctx, 'id', {}, null)
	])
		await expect(attempt()).rejects.toThrow('Agents cannot');
	await expect(
		decideProposal(db, ctx, '00000000-0000-7000-8000-000000000001', 'accepted')
	).rejects.toThrow('Proposal unavailable');
});

it('rejects master uploads and both queue paths even with a mismatched privileged role', async () => {
	await expect(startMasterUpload(db, {} as never, ctx, 'recording', {})).rejects.toMatchObject({
		status: 403
	});
	const input = { operation: 'loudness' };
	await expect(queueAudioKitJob(db, ctx, 'recording', 'master', input)).rejects.toMatchObject({
		status: 403
	});
	await expect(queueJobForLatestMaster(db, ctx, 'recording', input)).rejects.toMatchObject({
		status: 403
	});
});

it('requires a matching write key for agent catalogue creates', async () => {
	for (const apiKey of [
		undefined,
		{ id: 'key', actorId: 'agent', scopes: ['catalog:read' as const] },
		{ id: 'key', actorId: 'other', scopes: ['catalog:write' as const] }
	]) {
		await expect(createArtist(db, { ...ctx, apiKey }, { displayName: 'Fixture' })).rejects.toThrow(
			'write key'
		);
	}
});
