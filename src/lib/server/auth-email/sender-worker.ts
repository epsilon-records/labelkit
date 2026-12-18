// Imported by the offline runner and tests only. Never accept a hostname, provider
// id, secret, verification result or callback URL from an HTTP request.
import type postgres from 'postgres';
import { z } from 'zod';
import type { KeyRing } from '../audiokit-credentials';
import { prepareSender, senderDomain } from './sender-settings';

const id = z.uuid();
const dnsRecord = z.object({
	type: z.enum(['TXT', 'MX', 'CNAME']),
	name: z.string().min(1).max(253),
	value: z.string().min(1).max(4096),
	priority: z.number().int().optional()
});
const providerDomain = z.object({
	id,
	name: z.string(),
	status: z.string(),
	capabilities: z.object({ sending: z.string() }),
	records: z.array(dnsRecord).max(30)
});
const keyPage = z.object({
	data: z.array(z.object({ id, name: z.string() })),
	has_more: z.boolean()
});
const keyName = (attempt: string) => 'lk-auth-' + attempt;

export function senderProvider(admin: string, http: typeof fetch) {
	if (!admin.trim()) throw new Error('Missing sender administration credential');
	async function request(path: string, method = 'GET', body?: unknown): Promise<unknown> {
		const response = await http('https://api.resend.com/' + path, {
			method,
			redirect: 'error',
			signal: AbortSignal.timeout(8000),
			headers: {
				authorization: 'Bearer ' + admin,
				'content-type': 'application/json',
				'user-agent': 'LabelKit-Sender/1'
			},
			body: body === undefined ? undefined : JSON.stringify(body)
		});
		if (method === 'DELETE' && response.status === 404) return;
		if (!response.ok) throw new Error('Sender provider refused request');
		if (method !== 'DELETE') return response.json();
	}
	return {
		async create(domain: string) {
			const created = z.object({ id, name: z.literal(domain) }).parse(
				await request('domains', 'POST', {
					name: domain,
					open_tracking: false,
					click_tracking: false
				})
			);
			return created.id;
		},
		async inspect(remote: string, domain: string) {
			const result = providerDomain.parse(await request('domains/' + id.parse(remote)));
			if (
				result.id !== remote ||
				result.name !== domain ||
				result.capabilities.sending !== 'enabled'
			)
				throw new Error('Unexpected sending domain');
			return result;
		},
		async verify(remote: string) {
			await request('domains/' + id.parse(remote) + '/verify', 'POST');
		},
		async issue(remote: string, attempt: string) {
			const body = {
				name: keyName(attempt),
				permission: 'sending_access',
				domain_id: id.parse(remote)
			};
			return z
				.object({ id, token: z.string().regex(/^\S+$/) })
				.parse(await request('api-keys', 'POST', body));
		},
		async recover(attempt: string) {
			let after = '';
			const matches: string[] = [];
			for (let index = 0; index < 100; index++) {
				const page = keyPage.parse(await request('api-keys?limit=100' + after));
				for (const key of page.data) if (key.name === keyName(attempt)) matches.push(key.id);
				const last = page.data.at(-1);
				if (!page.has_more) return matches;
				if (!last || after === '&after=' + last.id) throw new Error('Incomplete key list');
				after = '&after=' + last.id;
			}
			throw new Error('Key pagination limit exceeded');
		},
		async revoke(remote: string) {
			await request('api-keys/' + id.parse(remote), 'DELETE');
		}
	};
}

type Job = { org_id: string; revision: string; pending: string; challenge: string };
type Dependencies = {
	provider: ReturnType<typeof senderProvider>;
	ring: KeyRing;
	txt: (name: string) => Promise<string[][]>;
};

async function processClaim(db: postgres.ISql, job: Job, { provider, ring, txt }: Dependencies) {
	const { org_id: orgId, revision, pending: domain, challenge } = job;
	const advance = async (
		step: string,
		records: unknown = [],
		intent: string | null = null,
		remote: string | null = null,
		sealed: string | null = null
	) => {
		const [row] =
			await db`select sender_ops.advance(${orgId},${revision},${step},${JSON.stringify(records)}::jsonb,${intent},${remote},${sealed}) as result`;
		return row.result as string | null;
	};
	const controls = async () =>
		(await txt('_labelkit-sender.' + domain)).some(
			(chunks) => chunks.join('') === 'labelkit-sender=' + challenge
		);
	try {
		if (senderDomain(domain) !== domain || !challenge) return await advance('blocked');
		if (!(await controls())) return await advance('retry');
		// Preflight owner and conflict checks before any account mutation.
		if (!(await advance('preflight'))) return;
		const [known] = await db`select provider_id from sender_ops.domains where domain=${domain}`;
		const remote: string = known?.provider_id ?? (await provider.create(domain));
		if (!known)
			await db`insert into sender_ops.domains(domain,provider_id) values(${domain},${remote})`;
		const info = await provider.inspect(remote, domain);
		if (info.status !== 'verified') {
			if (known && info.status !== 'pending') await provider.verify(remote);
			return await advance('dns', info.records);
		}
		const attempt = await advance('reserve');
		if (!attempt) return;
		const issued = await provider.issue(remote, attempt);
		await db`select sender_ops.issued(${attempt},${issued.id})`;
		// Recheck both proofs after the external call. A stale revision can never publish.
		const current = await provider.inspect(remote, domain);
		const control = await controls();
		const prepared = await prepareSender(orgId, domain, ring, async () => ({
			control: { orgId, domain, verified: control },
			provider: { domain: current.name, verified: current.status === 'verified' },
			key: { domain: current.name, permission: 'sending_access', secret: issued.token }
		}));
		if (!prepared) return await advance('retry');
		return await advance('publish', [], attempt, issued.id, prepared.resendKeySealed);
	} catch {
		// A commit acknowledgement can be lost. Never delete an issued key here.
		// Read its durable state under the worker lock on the next sweep.
		await advance('retry');
		throw new Error('Sender setup needs retry');
	}
}

// One direct, reserved connection (no transaction pooler). No transaction spans
// a network call. The session lock serialises orphan recovery with issuance.
export async function runSenderWorker(db: postgres.ISql, deps: Dependencies) {
	const [lock] = await db`select pg_try_advisory_lock(526,1) as acquired`;
	if (!lock.acquired) return false;
	let failures = 0;
	try {
		const cleanup = async () => {
			const retired =
				await db`select attempt,provider_id from sender_ops.keys where state<>'active' order by created_at`;
			for (const row of retired) {
				try {
					const ids: string[] = row.provider_id
						? [row.provider_id]
						: await deps.provider.recover(row.attempt);
					// A missing response may still be in flight. Keep an unmatched intent for reconciliation.
					if (ids.length !== 1) {
						failures++;
						continue;
					}
					for (const remote of ids) await deps.provider.revoke(remote);
					await db`select sender_ops.cleaned(${row.attempt})`;
				} catch {
					failures++;
				}
			}
		};
		await cleanup();
		const jobs = await db<
			Job[]
		>`select org_id,revision,pending,challenge from sender_ops.settings where phase='queued' order by last_request limit 25`;
		for (const job of jobs) {
			try {
				await processClaim(db, job, deps);
			} catch {
				failures++;
			}
		}
		if (jobs.length) await cleanup();
		if (failures) throw new Error('Sender worker needs reconciliation');
		return true;
	} finally {
		await db`select pg_advisory_unlock(526,1)`;
	}
}
