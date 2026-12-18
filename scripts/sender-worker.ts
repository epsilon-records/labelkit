import { Resolver } from 'node:dns/promises';
import postgres from 'postgres';
import { parseKeyRing } from '../src/lib/server/audiokit-credentials';
import { runSenderWorker, senderProvider } from '../src/lib/server/auth-email/sender-worker';

async function main() {
	const url = process.env.SENDER_WORKER_DATABASE_URL;
	const token = process.env.SENDER_WORKER_RESEND_ADMIN;
	if (!url || !token) throw new Error('Sender worker is not configured');
	const ring = parseKeyRing(process.env.AUDIOKIT_CREDENTIALS_KEY);
	const resolver = new Resolver({ timeout: 3000, tries: 2 });
	const pool = postgres(url, { max: 1, prepare: false, onnotice: () => {}, connect_timeout: 5 });
	try {
		const db = await pool.reserve();
		try {
			await db`set role labelkit_sender_worker`;
			await runSenderWorker(db, {
				provider: senderProvider(token, fetch),
				ring,
				txt: (name) => resolver.resolveTxt(name)
			});
		} finally {
			db.release();
		}
	} finally {
		await pool.end();
	}
}
main().catch(() => {
	console.error('Sender worker failed. Check pending requests and key reconciliation.');
	process.exitCode = 1;
});
