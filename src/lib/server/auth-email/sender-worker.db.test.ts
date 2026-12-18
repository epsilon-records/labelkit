import { randomBytes, randomUUID } from 'node:crypto';
import { expect, it, vi } from 'vitest';
import { createTestDb } from '../test-db';
import { orgs, memberships } from '../db/schema';
import { parseKeyRing } from '../audiokit-credentials';
import { brandedSender } from './branding';
import { runSenderWorker } from './sender-worker';

const domain = 'auth.example.com';
async function fixture() {
	const { client, db } = await createTestDb();
	const [a, b] = await db
		.insert(orgs)
		.values([
			{ name: 'Label A', slug: 'a' },
			{ name: 'Label B', slug: 'b' }
		])
		.returning();
	const owner = randomUUID(),
		viewer = randomUUID();
	await db.insert(memberships).values([
		{ userId: owner, orgId: a.id, role: 'owner' },
		{ userId: owner, orgId: b.id, role: 'owner' },
		{ userId: viewer, orgId: a.id, role: 'viewer' }
	]);
	const change = async (
		org: string,
		op: string,
		seen: string | null = null,
		actor: string = owner,
		pin = org
	) =>
		client.begin(async (tx) => {
			await tx`set local role labelkit_app`;
			await tx`select set_config('request.jwt.claim.sub',${actor},true),set_config('app.pinned_org',${pin},true)`;
			const [row] = await tx`select app.change_sender(${org},${seen},${op},${domain}) as ok`;
			return row.ok as boolean;
		});
	const settings = async (org: string) => {
		const [row] = await client`select * from sender_ops.settings where org_id=${org}`;
		return row;
	};
	const next = async (org: string, op: string) => change(org, op, (await settings(org)).revision);
	const credentialsKey = 'test:' + randomBytes(32).toString('base64');
	const ring = parseKeyRing(credentialsKey);
	const issued = new Map<string, string>();
	const provider = {
		create: vi.fn(async () => randomUUID()),
		inspect: vi.fn(async (id: string) => ({
			id,
			name: domain,
			capabilities: { sending: 'enabled' },
			status: 'verified',
			records: [{ name: 'send', type: 'TXT' as const, value: 'mock' }]
		})),
		verify: vi.fn(async () => {}),
		issue: vi.fn(async (_id: string, attempt: string) => {
			const id = randomUUID();
			issued.set(attempt, id);
			return { id, token: 'synthetic-' + id };
		}),
		recover: vi.fn(async (attempt: string) => (issued.has(attempt) ? [issued.get(attempt)!] : [])),
		revoke: vi.fn(async (_id: string) => {})
	};
	const txt = vi.fn(async (name: string) => {
		expect(name).toBe('_labelkit-sender.' + domain);
		const rows = await client`select challenge from sender_ops.settings where pending=${domain}`;
		return rows.map((row) => ['labelkit-sender=', row.challenge as string]);
	});
	const run = async () => {
		const connection = await client.reserve();
		try {
			await connection`set role labelkit_sender_worker`;
			await runSenderWorker(connection, { provider, ring, txt });
		} finally {
			await connection`reset role`;
			connection.release();
		}
	};
	return {
		client,
		a: a.id,
		b: b.id,
		owner,
		viewer,
		change,
		settings,
		next,
		provider,
		txt,
		run,
		credentialsKey
	};
}

it('serialises owner edits, refuses pinned and non-owner writes, protects private state and verifies fresh proof', async () => {
	const { client, a, b, owner, viewer, change, next, settings, provider, txt, run } =
		await fixture();
	expect(await change(a, 'start', null, viewer)).toBe(false);
	expect(await change(b, 'start', null, owner, a)).toBe(false);
	await expect(
		client.begin(async (tx) => {
			await tx`set local role labelkit_app`;
			await tx`select * from sender_ops.keys`;
		})
	).rejects.toMatchObject({ code: '42501' });
	expect((await Promise.all([change(a, 'start'), change(a, 'start')])).sort()).toEqual([
		false,
		true
	]);
	const initial = await settings(a);
	await next(a, 'check');
	expect(await change(a, 'cancel', initial.revision)).toBe(false);
	txt.mockResolvedValueOnce([['wrong']]);
	await run();
	expect(provider.create).not.toHaveBeenCalled();
	expect((await settings(a)).phase).toBe('retry');
	await next(a, 'check');
	provider.inspect.mockImplementationOnce(async (id) => ({
		id,
		name: domain,
		status: 'not_started',
		capabilities: { sending: 'enabled' },
		records: [{ name: 'send', type: 'TXT', value: 'mock' }]
	}));
	await run();
	expect((await settings(a)).phase).toBe('dns');
	expect(provider.issue).not.toHaveBeenCalled();
	await next(a, 'check');
	await client`update sender_ops.settings set expires=now() where org_id=${a}`;
	await run();
	expect(provider.issue).not.toHaveBeenCalled();
	expect((await settings(a)).phase).toBe('blocked');
});

it('only one label wins, rotation is atomic, failed revocation retries without exposing a secret', async () => {
	const { client, a, b, change, next, settings, provider, run, credentialsKey } = await fixture();
	await Promise.all([change(a, 'start'), change(b, 'start')]);
	await Promise.all([next(a, 'check'), next(b, 'check')]);
	await Promise.all([run(), run()]);
	const active = async () => client`select * from org_auth_senders`;
	const rows = await active();
	expect(rows).toHaveLength(1);
	const org = rows[0].org_id;
	expect((await settings(org === a ? b : a)).phase).toBe('blocked');
	const key = provider.issue.mock.results[0].value;
	const first = await key;
	expect(
		brandedSender(
			{
				orgId: org,
				name: null,
				displayName: null,
				senderDomain: domain,
				senderKeySealed: rows[0].resend_key_sealed
			},
			{ credentialsKey, labelkitKey: 'default' }
		).key
	).toBe(first.token);
	await client`update sender_ops.settings set last_request=null where org_id=${org}`;
	await next(org, 'start');
	await next(org, 'check');
	provider.revoke.mockRejectedValueOnce(new Error('offline'));
	await expect(run()).rejects.toThrow('reconciliation');
	expect((await active())[0].resend_key_sealed).not.toBe(rows[0].resend_key_sealed);
	await run();
	expect(provider.revoke).toHaveBeenLastCalledWith(first.id);
	await next(org, 'remove');
	expect(await active()).toHaveLength(0);
	await run();
	expect(await client`select * from sender_ops.keys`).toHaveLength(0);
	const audit = await client`select action,after from audit_log where entity='auth_sender'`;
	expect(audit.filter((row) => row.action === 'sender_publish')).toHaveLength(2);
	expect(JSON.stringify(audit)).not.toContain('synthetic-');
});

it('cancellation during issue prevents publication and reconciles the orphan', async () => {
	const { client, a, change, next, provider, run } = await fixture();
	await change(a, 'start');
	await next(a, 'check');
	const orphan = randomUUID();
	provider.issue.mockImplementationOnce(async () => {
		await next(a, 'cancel');
		return { id: orphan, token: 'synthetic' };
	});

	await run();
	expect(await client`select * from org_auth_senders`).toHaveLength(0);
	expect(provider.revoke).toHaveBeenCalledWith(orphan);
	expect(provider.recover).not.toHaveBeenCalled();
});

it('reconciles an ambiguous creation response and requires a fresh retry', async () => {
	const { client, a, change, next, provider, run, settings } = await fixture();
	await change(a, 'start');
	await next(a, 'check');
	const orphan = randomUUID();
	provider.issue.mockRejectedValueOnce(new Error('lost response'));
	provider.recover.mockResolvedValueOnce([orphan]);
	await expect(run()).rejects.toThrow('reconciliation');
	expect(provider.revoke).toHaveBeenCalledWith(orphan);
	expect((await settings(a)).phase).toBe('retry');
	expect(await client`select * from org_auth_senders`).toHaveLength(0);
	await next(a, 'check');
	await run();
	expect(await client`select * from org_auth_senders`).toHaveLength(1);
});

it('a closed label leaves the queue without a provider mutation', async () => {
	const { client, a, change, next, settings, provider, run } = await fixture();
	await change(a, 'start');
	await next(a, 'check');
	await client`update orgs set closed_at=now(), purge_after=now()+interval '30 days' where id=${a}`;
	await run();
	expect((await settings(a)).phase).toBe('blocked');
	expect(provider.create).not.toHaveBeenCalled();
	expect(provider.issue).not.toHaveBeenCalled();
});

it('withdrawn DNS proof during rotation preserves the previous key and revokes only the new one', async () => {
	const { client, a, change, next, settings, provider, txt, run } = await fixture();
	await change(a, 'start');
	await next(a, 'check');
	await run();
	const before = await client`select * from org_auth_senders`;
	expect(before).toHaveLength(1);
	await client`update sender_ops.settings set last_request=null where org_id=${a}`;
	await next(a, 'start');
	await next(a, 'check');
	const token = (await settings(a)).challenge;
	txt.mockResolvedValueOnce([['labelkit-sender=', token]]).mockResolvedValueOnce([]);
	await run();
	expect((await settings(a)).phase).toBe('retry');
	expect(await client`select * from org_auth_senders`).toEqual(before);
	expect(provider.revoke).toHaveBeenCalledExactlyOnceWith(
		(await provider.issue.mock.results[1].value).id
	);
});
