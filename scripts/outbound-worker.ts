import postgres from 'postgres';
import { parseKeyRing } from '../src/lib/server/audiokit-credentials';
import { runOutboundWorker } from '../src/lib/server/outbound-worker';

async function main() {
	const url = process.env.OUTBOUND_WORKER_DATABASE_URL;
	if (!url) throw new Error('Missing worker connection');
	const ring = parseKeyRing(process.env.AUDIOKIT_CREDENTIALS_KEY);
	const pool = postgres(url, { max: 1, prepare: false, onnotice: () => {}, connect_timeout: 5 });
	try {
		const db = await pool.reserve();
		try {
			await db`set role labelkit_outbound_worker`;
			await runOutboundWorker(db, ring);
		} finally {
			db.release();
		}
	} finally {
		await pool.end();
	}
}
main().catch(() => {
	console.error('Outbound worker failed. Check database access and signing key configuration.');
	process.exitCode = 1;
});
