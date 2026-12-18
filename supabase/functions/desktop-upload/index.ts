import postgres from 'postgres';
import { must, publishableKey } from '../_shared/config.ts';
import { userId } from '../_shared/db.ts';
import { createR2Storage } from '../../../src/lib/server/storage/r2.ts';
import { transfer } from './transfer.ts';

const env = { get: (name: string) => Deno.env.get(name) };
const db = postgres(must(env, 'UPLOAD_DATABASE_URL'), { prepare: false, max: 2, idle_timeout: 10 });
const storage = createR2Storage({
	accountId: must(env, 'R2_ACCOUNT_ID'),
	accessKeyId: must(env, 'R2_ACCESS_KEY_ID'),
	secretAccessKey: must(env, 'R2_SECRET_ACCESS_KEY'),
	bucket: must(env, 'R2_MASTERS_BUCKET')
});

Deno.serve(async (request) => {
	const token = /^Bearer (\S+)$/i.exec(request.headers.get('authorization') ?? '')?.[1];
	if (!token || request.method !== 'POST') return new Response(null, { status: 401 });
	try {
		const actor = await userId({
			url: must(env, 'SUPABASE_URL'),
			key: publishableKey(env),
			userToken: token,
			fetch
		});
		if (!actor) return new Response(null, { status: 401 });
		if (Number(request.headers.get('content-length')) > 100000)
			return new Response(null, { status: 413 });
		return Response.json(await transfer(db, storage, actor, await request.json()), {
			headers: { 'Cache-Control': 'no-store' }
		});
	} catch {
		// Storage and database errors can contain credentials. Never forward or log them.
		return new Response(null, { status: 503 });
	}
});
