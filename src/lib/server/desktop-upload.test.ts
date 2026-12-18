import { createHash, randomUUID } from 'node:crypto';
import { it, expect, vi } from 'vitest';
import { transfer } from '../../../supabase/functions/desktop-upload/transfer';
import { createTestDb } from './test-db';
import { orgs, memberships } from './db/schema';
import { createR2Storage } from './storage/r2';

async function fixture() {
	const { client, db } = await createTestDb();
	const user = randomUUID();
	const [{ id: org }] = await db
		.insert(orgs)
		.values({ slug: 'assets', name: 'Assets' })
		.returning();
	await db
		.insert(memberships)
		.values({ userId: user, orgId: org, role: 'owner', onboardedAt: new Date() });
	const wav = Buffer.from('RIFF0000WAVEfmt ');
	const start = {
		org,
		id: randomUUID(),
		owner: randomUUID(),
		release: randomUUID(),
		bytes: wav.length,
		format: 'WAV' as const,
		digest: createHash('sha256').update(wav).digest('hex'),
		action: 'start'
	};
	const storage = createR2Storage(
		{ bucket: 'local', accountId: 'test', secretAccessKey: 'fake', accessKeyId: 'fake' },
		async () => {
			throw new Error('unexpected storage operation');
		}
	);
	storage.createMultipart = vi.fn(async () => randomUUID());
	storage.abortMultipart = vi.fn(async () => {});
	storage.remove = vi.fn(async () => {});
	storage.isMissing = async () => true;
	storage.head = async () => ({ size: wav.length });
	storage.presignGet = async () => 'https://fake.invalid';
	const send = (action: string, extra: Partial<Parameters<typeof transfer>[3]> = {}, body = wav) =>
		transfer(
			client,
			storage,
			user,
			{ ...start, action, ...extra },
			async () => new Response(new Uint8Array(body))
		);
	return { send, start, storage, client, wav };
}

it('pins every action to a writable label, the initiating user and immutable file', async () => {
	const { send, storage, start, client } = await fixture();
	expect(await send('start', { org: randomUUID() })).toMatchObject({ status: 'denied' });
	expect(storage.createMultipart).not.toHaveBeenCalled();
	expect(await send('start')).toMatchObject({ status: 'pending' });
	expect(await send('start')).toMatchObject({ status: 'pending' });
	expect(storage.createMultipart).toHaveBeenCalledTimes(1);
	expect(await send('part', { part: 1, owner: randomUUID() })).toMatchObject({ status: 'denied' });
	expect(await send('part', { part: 2 })).toMatchObject({ status: 'invalid' });
	const signed = await send('part', { part: 1 });
	expect(signed.url).toContain(`orgs/${start.org}/desktop/${start.release}/`);
	expect(signed.url).toContain('X-Amz-Expires=900');
	const second = randomUUID();
	await client`insert into memberships(org_id,user_id,role,onboarded_at)
		values(${start.org},${second},'owner',now())`;
	expect(
		await transfer(client, storage, second, { ...start, action: 'part', part: 1 })
	).toMatchObject({
		status: 'denied'
	});
	await client`update memberships set role='viewer' where user_id<>${second}`;
	expect(await send('part', { part: 1 })).toMatchObject({ status: 'denied' });
});

it('serializes competing starts, frees cancelled slots, expires stale part URLs', async () => {
	const { send, storage, client } = await fixture();
	await send('start');
	const results = await Promise.all(
		Array.from({ length: 10 }, () => send('start', { id: randomUUID() }))
	);
	expect(results.filter((x) => x.status === 'full')).toHaveLength(1);
	expect(storage.createMultipart).toHaveBeenCalledTimes(10);
	expect(await send('cancel')).toMatchObject({ status: 'cancelled' });
	expect(await send('part', { part: 1 })).toMatchObject({ status: 'cancelled' });
	const id = randomUUID();
	expect(await send('start', { id })).toMatchObject({ status: 'pending' });
	await client`update app.desktop_uploads set touched=now()-interval '25 hours' where id=${id}`;
	expect(await send('part', { id, part: 1 })).toMatchObject({ status: 'expired' });
	expect(storage.abortMultipart).toHaveBeenCalledTimes(2);
});

it.each(['WAV', 'PNG', 'JPEG'] as const)(
	'verifies stored %s bytes, including lost completion responses',
	async (format) => {
		const { send, start, wav, storage } = await fixture();
		const data = Buffer.from(wav);
		if (format === 'PNG') Buffer.from('89504e470d0a1a0a', 'hex').copy(data);
		if (format === 'JPEG') Buffer.from('ffd8ff', 'hex').copy(data);
		const file = {
			format,
			owner: format === 'WAV' ? start.owner : start.release,
			digest: createHash('sha256').update(data).digest('hex')
		};
		await send('start', file);
		storage.head = vi.fn().mockResolvedValueOnce(null).mockResolvedValue({ size: data.length });
		storage.completeMultipart = vi.fn(async () => {});
		expect(await send('finish', { ...file, tags: ['"aa"'] })).toMatchObject({
			status: 'verifying'
		});
		expect(await send('finish', { ...file, tags: ['"aa"'] })).toMatchObject({
			status: 'verifying'
		});
		expect(storage.completeMultipart).toHaveBeenCalledTimes(1);
		expect(await send('verify', file, data)).toMatchObject({ status: 'ready' });
		expect(await send('cancel', file)).toMatchObject({ status: 'ready' });
		expect(storage.remove).not.toHaveBeenCalled();
	}
);

it('rejects same-size corrupted bytes and removes the unverified object', async () => {
	const { send, storage, wav } = await fixture();
	await send('start');
	await send('finish', { tags: ['aa'] });
	wav[13] ^= 1;
	expect(await send('verify', {}, wav)).toMatchObject({ status: 'rejected' });
	expect(storage.remove).toHaveBeenCalledOnce();
});
