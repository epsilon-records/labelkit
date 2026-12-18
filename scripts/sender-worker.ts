import { Resolver } from 'node:dns/promises';
import postgres from 'postgres';
import { parseKeyRing } from '../src/lib/server/audiokit-credentials';
import { runSenderWorker, senderProvider } from '../src/lib/server/auth-email/sender-worker';

async function main() {
	const verify = process.argv[2] === '--verify';
	if (process.argv.length !== (verify ? 3 : 2)) throw new Error('Invalid arguments');
	const url = new URL(process.env.SENDER_WORKER_DATABASE_URL ?? '');
	const ring = parseKeyRing(process.env.AUDIOKIT_CREDENTIALS_KEY);
	if (
		!['postgres:', 'postgresql:'].includes(url.protocol) ||
		url.username !== 'labelkit_sender_login' ||
		!url.password ||
		!/^db\.[a-z0-9]+\.supabase\.co$/.test(url.hostname) ||
		(url.port && url.port !== '5432') ||
		url.pathname !== '/postgres' ||
		url.search ||
		url.hash
	)
		throw new Error('Expected direct worker connection');
	const pool = postgres({
		host: url.hostname,
		port: 5432,
		database: 'postgres',
		user: url.username,
		password: decodeURIComponent(url.password),
		ssl: { rejectUnauthorized: true, servername: url.hostname },
		max: 1,
		prepare: false,
		onnotice: () => {},
		connect_timeout: 5,
		connection: { statement_timeout: 8000, lock_timeout: 3000, application_name: 'labelkit-sender' }
	});
	try {
		const db = await pool.reserve();
		try {
			const [login] = await db`select ssl and session_user='labelkit_sender_login'
				and current_user=session_user and not has_schema_privilege('sender_ops','usage')
				and not (rolsuper or rolinherit or rolcreaterole or rolcreatedb or rolreplication or rolbypassrls)
				and not exists (select from pg_auth_members where member=r.oid and
					(roleid <> 'labelkit_sender_worker'::regrole or admin_option or inherit_option or not set_option))
				as safe from pg_stat_ssl, pg_roles r where pid=pg_backend_pid() and rolname=session_user`;
			if (!login?.safe) throw new Error('Unsafe login');
			await db`set role labelkit_sender_worker`;
			if (verify) {
				const [check] = await db`select current_user='labelkit_sender_worker'
					and has_table_privilege('sender_ops.domains','insert')
					and has_function_privilege('sender_ops.advance(uuid,uuid,text,jsonb,uuid,uuid,text)','execute')
					and has_function_privilege('sender_ops.issued(uuid,uuid)','execute')
					and has_function_privilege('sender_ops.cleaned(uuid)','execute')
					and pg_try_advisory_lock(526,1) as ready`;
				if (!check.ready) throw new Error('Worker unavailable');
				await db`select 1 from sender_ops.settings, sender_ops.keys, sender_ops.domains limit 0`;
				const [lock] = await db`select pg_advisory_unlock(526,1) as held`;
				if (!lock.held) throw new Error('Lost session');
				console.log('Sender database verification passed');
				return;
			}
			const resolver = new Resolver({ timeout: 3000, tries: 2 });
			const ran = await runSenderWorker(db, {
				provider: senderProvider(process.env.SENDER_WORKER_RESEND_ADMIN ?? '', fetch),
				ring,
				txt: (name) => resolver.resolveTxt(name)
			});
			if (!ran) process.exitCode = 2;
		} finally {
			db.release();
		}
	} finally {
		await pool.end({ timeout: 2 });
	}
}
main().catch(() => {
	console.error(
		'Sender worker failed. Check configuration, pending requests and key reconciliation.'
	);
	process.exitCode = 1;
});
