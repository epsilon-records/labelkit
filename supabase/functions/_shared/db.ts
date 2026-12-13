/**
 * The few Supabase calls the Promote functions make, over plain HTTP so there is no client library
 * to pin. `key` is the service role key for the publisher's work, or the publishable key with a
 * user's token for anything done on a user's behalf.
 */
import type { Fetch } from './promote.ts';

export interface Supa {
	url: string;
	key: string;
	/** A user's access token; when absent, the key itself is the caller (service role). */
	userToken?: string;
	fetch: Fetch;
}

function headers(s: Supa, extra: Record<string, string> = {}): Record<string, string> {
	const h: Record<string, string> = { apikey: s.key, ...extra };
	// Legacy keys are JWTs and go in Authorization too; the newer sb_secret_ keys go in apikey only.
	if (s.userToken) h.Authorization = `Bearer ${s.userToken}`;
	else if (s.key.startsWith('eyJ')) h.Authorization = `Bearer ${s.key}`;
	return h;
}

export async function rpc<T>(s: Supa, name: string, args: Record<string, unknown>): Promise<T> {
	const response = await s.fetch(`${s.url}/rest/v1/rpc/${name}`, {
		method: 'POST',
		headers: headers(s, { 'Content-Type': 'application/json' }),
		body: JSON.stringify(args)
	});
	const text = await response.text();
	if (!response.ok) throw new Error(`${name}: ${response.status} ${text.slice(0, 300)}`);
	return (text ? JSON.parse(text) : null) as T;
}

export async function select<T>(s: Supa, table: string, query: string): Promise<T[]> {
	const response = await s.fetch(`${s.url}/rest/v1/${table}?${query}`, { headers: headers(s) });
	const text = await response.text();
	if (!response.ok) throw new Error(`${table}: ${response.status} ${text.slice(0, 300)}`);
	return JSON.parse(text) as T[];
}

/** The signed-in user behind a token, or null. */
export async function userId(s: Supa): Promise<string | null> {
	const response = await s.fetch(`${s.url}/auth/v1/user`, { headers: headers(s) });
	if (!response.ok) return null;
	const body = (await response.json()) as { id?: string };
	return body.id ?? null;
}

const BUCKET = 'promote-media';
const encodePath = (path: string) => path.split('/').map(encodeURIComponent).join('/');

/** A link the platform can fetch the media from for the next hour. */
export async function signedUrl(s: Supa, path: string): Promise<string> {
	const response = await s.fetch(`${s.url}/storage/v1/object/sign/${BUCKET}/${encodePath(path)}`, {
		method: 'POST',
		headers: headers(s, { 'Content-Type': 'application/json' }),
		body: JSON.stringify({ expiresIn: 3600 })
	});
	const body = (await response.json()) as { signedURL?: string; message?: string };
	if (!response.ok || !body.signedURL)
		throw new Error(`media link: ${body.message ?? response.status}`);
	return `${s.url}/storage/v1${body.signedURL}`;
}

/** The size of a stored file, without downloading it. */
export async function size(s: Supa, path: string): Promise<number> {
	const response = await s.fetch(`${s.url}/storage/v1/object/${BUCKET}/${encodePath(path)}`, {
		method: 'HEAD',
		headers: headers(s)
	});
	const length = Number(response.headers.get('content-length'));
	if (!response.ok || !Number.isFinite(length) || length <= 0)
		throw new Error(`media: ${response.status}`);
	return length;
}

/** Bytes start..end (inclusive) of a stored file. */
export async function range(
	s: Supa,
	path: string,
	start: number,
	end: number
): Promise<Uint8Array<ArrayBuffer>> {
	const response = await s.fetch(`${s.url}/storage/v1/object/${BUCKET}/${encodePath(path)}`, {
		headers: headers(s, { Range: `bytes=${start}-${end}` })
	});
	if (response.status === 200) {
		// A server that ignored the range would send the whole file; never read that into memory.
		const length = Number(response.headers.get('content-length'));
		if (!(start === 0 && length === end + 1)) {
			await response.body?.cancel();
			throw new Error('media: storage ignored the range request');
		}
	} else if (response.status !== 206) {
		await response.body?.cancel();
		throw new Error(`media: ${response.status}`);
	}
	const bytes = new Uint8Array(await response.arrayBuffer());
	if (bytes.byteLength !== end - start + 1) throw new Error('media: short read');
	return bytes;
}

/** Deletes every file under a folder of the bucket (a purged label's media). */
export async function removeFolder(s: Supa, folder: string): Promise<number> {
	let removed = 0;
	for (;;) {
		const response = await s.fetch(`${s.url}/storage/v1/object/list/${BUCKET}`, {
			method: 'POST',
			headers: headers(s, { 'Content-Type': 'application/json' }),
			body: JSON.stringify({ prefix: `${folder}/`, limit: 100, offset: 0 })
		});
		if (!response.ok) throw new Error(`list ${folder}: ${response.status}`);
		const items = (await response.json()) as { name: string }[];
		if (items.length === 0) return removed;
		const del = await s.fetch(`${s.url}/storage/v1/object/${BUCKET}`, {
			method: 'DELETE',
			headers: headers(s, { 'Content-Type': 'application/json' }),
			body: JSON.stringify({ prefixes: items.map((i) => `${folder}/${i.name}`) })
		});
		if (!del.ok) throw new Error(`delete ${folder}: ${del.status}`);
		removed += items.length;
	}
}
