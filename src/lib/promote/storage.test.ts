import { describe, expect, it } from 'vitest';
import { range, type Supa } from '../../../supabase/functions/_shared/db';

function storage(status: number, body: Uint8Array, headers: Record<string, string> = {}) {
	let read = false;
	const db: Supa = {
		url: 'https://x.supabase.co',
		key: 'sb_secret_test',
		fetch: async () => {
			// highWaterMark 0: the body is only pulled when something reads it.
			const stream = new ReadableStream(
				{
					pull(c) {
						read = true;
						c.enqueue(body);
						c.close();
					}
				},
				{ highWaterMark: 0 }
			);
			return new Response(stream, {
				status,
				headers: { 'content-length': String(body.byteLength), ...headers }
			});
		}
	};
	return { db, wasRead: () => read };
}

describe('ranged media reads', () => {
	it('returns the part asked for', async () => {
		const { db } = storage(206, new Uint8Array(10));
		expect((await range(db, 'o/f.mp4', 10, 19)).byteLength).toBe(10);
	});

	it('refuses a whole file sent in place of a range, without reading it', async () => {
		const { db, wasRead } = storage(200, new Uint8Array(1000));
		await expect(range(db, 'o/f.mp4', 100, 199)).rejects.toThrow('ignored the range');
		expect(wasRead()).toBe(false);
	});

	it('accepts a 200 that is exactly the range asked for', async () => {
		const { db } = storage(200, new Uint8Array(50));
		expect((await range(db, 'o/f.mp4', 0, 49)).byteLength).toBe(50);
	});

	it('refuses a short read', async () => {
		const { db } = storage(206, new Uint8Array(5));
		await expect(range(db, 'o/f.mp4', 0, 9)).rejects.toThrow('short read');
	});
});
