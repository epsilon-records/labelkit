import { Buffer } from 'node:buffer';
import { createHash } from 'node:crypto';
import type postgres from 'postgres';
import type { MasterStorage } from '../../../src/lib/server/storage/r2.ts';
import { REQUEST_LIMITS, UPLOAD_IDLE_HOURS } from '../../../src/lib/server/request-limits.ts';

const PART = 8 * 1024 * 1024;
const types = { WAV: 'audio/wav', JPEG: 'image/jpeg', PNG: 'image/png' };
type Format = keyof typeof types;
type Identity = {
	org: string;
	id: string;
	release: string;
	owner: string;
	format: Format;
	bytes: number;
	digest: string;
};
type RequestBody = Identity & { action: string; part?: number; tags?: string[] };
type Row = Identity & { actor: string; upload: string; status: string; expired: boolean };
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const key = (r: Identity) =>
	`orgs/${r.org}/desktop/${r.release}/${r.owner}/${r.id}.${r.format.toLowerCase()}`;
const result = (status: string, url?: string) => ({ status, url });

function valid(r: RequestBody) {
	return (
		r &&
		[r.org, r.id, r.release, r.owner].every((v) => typeof v === 'string' && uuid.test(v)) &&
		typeof r.format === 'string' &&
		Object.hasOwn(types, r.format) &&
		Number.isSafeInteger(r.bytes) &&
		r.bytes > 0 &&
		(r.format === 'WAV'
			? r.bytes <= 2 ** 32 && r.release !== r.owner
			: r.bytes <= 50000000 && r.release === r.owner) &&
		typeof r.digest === 'string' &&
		/^[a-f0-9]{64}$/.test(r.digest)
	);
}

async function verify(storage: MasterStorage, r: Identity, read: typeof fetch) {
	const response = await read(await storage.presignGet(key(r), 900), { redirect: 'error' });
	if (response.status !== 200 || !response.body) throw new Error('Read failed');
	const hash = createHash('sha256');
	const header = Buffer.alloc(12);
	let size = 0;
	for await (const chunk of response.body) {
		if (size < 12) header.set(chunk.subarray(0, 12 - size), size);
		size += chunk.length;
		if (size > r.bytes) return false;
		hash.update(chunk);
	}
	if (size !== r.bytes || hash.digest('hex') !== r.digest) return false;
	switch (r.format) {
		case 'WAV':
			return (
				/^(RIFF|BW64|RF64)/.test(header.toString('latin1')) &&
				header.toString('latin1', 8) === 'WAVE'
			);
		case 'JPEG':
			return header.subarray(0, 3).toString('hex') === 'ffd8ff';
		case 'PNG':
			return header.subarray(0, 8).toString('hex') === '89504e470d0a1a0a';
	}
}

// Only private, unverified objects can be discarded. Keep the row on ambiguous storage errors.
async function discard(storage: MasterStorage, r: Row) {
	if (r.status === 'pending') await storage.abortMultipart(key(r), r.upload);
	await storage.remove(key(r));
	if (!(await storage.isMissing(key(r)))) throw new Error('Cleanup unconfirmed');
}

export async function transfer(
	db: postgres.Sql,
	storage: MasterStorage,
	actor: string,
	r: RequestBody,
	read = fetch
) {
	if (!valid(r)) return result('invalid');
	const run = (verified?: boolean) =>
		db.begin(async (tx) => {
			await tx`select set_config('role','labelkit_app',true),set_config('request.jwt.claim.sub',${actor},true),set_config('app.pinned_org',${r.org},true)`;
			const [allowed] = await tx`select 1 from memberships m join orgs o on o.id=m.org_id
 where m.org_id=${r.org} and m.user_id=${actor} and m.onboarded_at is not null and o.closed_at is null and m.role in ('owner','catalog_manager')`;
			if (!allowed) return result('denied');
			if (r.action === 'start' || r.action === 'cancel') {
				await tx`select pg_advisory_xact_lock(hashtextextended('master-start:' || ${r.org}::uuid::text,0))`;
			}
			const rows = await tx<
				Row[]
			>`select org_id as org,id,actor,release_id as release,owner_id as owner,format,bytes::float8 as bytes,digest,upload_id as upload,status,
 touched < now()-make_interval(hours=>${UPLOAD_IDLE_HOURS}) as expired from app.desktop_uploads
 where org_id=${r.org} and (id=${r.id} or (${r.action === 'start'} and status in ('pending','verifying') and touched<now()-make_interval(hours=>${UPLOAD_IDLE_HOURS}))) order by id for update`;
			const row = rows.find((x) => x.id === r.id);
			if (
				row &&
				(row.actor !== actor ||
					row.release !== r.release ||
					row.owner !== r.owner ||
					row.format !== r.format ||
					row.bytes !== r.bytes ||
					row.digest !== r.digest)
			)
				return result('denied');
			for (const old of rows) {
				if (old.expired && ['pending', 'verifying'].includes(old.status)) {
					await discard(storage, old);
					await tx`update app.desktop_uploads set status='expired' where org_id=${r.org} and id=${old.id}`;
					old.status = 'expired';
				}
			}
			if (!row) {
				if (r.action !== 'start') return result(r.action === 'cancel' ? 'cancelled' : 'expired');
				const [count] =
					await tx`select (select count(*) from masters where org_id=${r.org} and status='pending')+
 (select count(*) from app.desktop_uploads where org_id=${r.org} and status in ('pending','verifying')) as n`;
				if (Number(count.n) >= REQUEST_LIMITS.open_uploads_per_label) return result('full');
				const upload = await storage.createMultipart(key(r), types[r.format]);
				await tx`insert into app.desktop_uploads(org_id,id,actor,release_id,owner_id,format,bytes,digest,upload_id)
 values(${r.org},${r.id},${actor},${r.release},${r.owner},${r.format},${r.bytes},${r.digest},${upload})`;
				return result('pending');
			}
			if (!['pending', 'verifying'].includes(row.status)) return result(row.status);
			async function mark(status: string) {
				await tx`update app.desktop_uploads set status=${status},touched=now() where org_id=${r.org} and id=${r.id}`;
				return result(status);
			}
			if (r.action === 'cancel') {
				await discard(storage, row);
				return mark('cancelled');
			}
			if (row.status === 'verifying') {
				if (verified === undefined) return result('verifying');
				if (!verified) await discard(storage, row);
				return mark(verified ? 'ready' : 'rejected');
			}
			const parts = Math.ceil(r.bytes / PART);
			if (
				r.action === 'part' &&
				r.part &&
				Number.isInteger(r.part) &&
				r.part >= 1 &&
				r.part <= parts
			) {
				const url = await storage.presignPart(key(row), row.upload, r.part, 900);
				await mark('pending');
				return result('pending', url);
			}
			if (
				r.action === 'finish' &&
				Array.isArray(r.tags) &&
				r.tags.length === parts &&
				r.tags.every((t) => typeof t === 'string' && /^"?[a-fA-F0-9-]{1,128}"?$/.test(t))
			) {
				// Completion may have succeeded before the database commit or response was lost.
				if (!(await storage.head(key(row))))
					await storage.completeMultipart(
						key(row),
						row.upload,
						r.tags.map((etag, i) => ({ partNumber: i + 1, etag }))
					);
				const object = await storage.head(key(row));
				if (!object) throw new Error('Missing object');
				if (object.size !== r.bytes) {
					await discard(storage, row);
					return mark('rejected');
				}
				return mark('verifying');
			}
			return result(r.action === 'start' ? 'pending' : 'invalid');
		});
	const state = await run();
	// Never hold a connection during the potentially multi-GiB read. Recheck membership and
	// the locked state before publishing, so concurrent cancellation always wins.
	if (state.status === 'verifying' && r.action === 'verify')
		return run(await verify(storage, r, read));
	return state;
}
