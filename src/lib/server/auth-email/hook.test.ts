import { describe, expect, it, vi } from 'vitest';
import { handleSendEmailHook, HOOK_BUDGET_MS, type HookConfig } from './hook';
import { inviterProof } from './inviter';
import { hookKey, signHook } from './signature';
import { randomHookSecret } from './test-secrets';

const SECRET = randomHookSecret();
const EPSILON = '019a0000-0000-7000-8000-00000000e951';
const OTHER = '019a0000-0000-7000-8000-0000000000b2';
const USER = '6f1c2b8e-1c1a-4d55-9a57-0b1f1b0a5c11';
const NOW = 1_794_400_000_000;

function payload(
	type = 'magiclink',
	metadata: Record<string, unknown> = {},
	data: Record<string, unknown> = {},
	userOver: Record<string, unknown> = {}
) {
	return JSON.stringify({
		user: {
			id: USER,
			aud: 'authenticated',
			role: 'authenticated',
			email: 'staff@example.test',
			phone: '',
			app_metadata: {},
			user_metadata: metadata,
			identities: [],
			created_at: '2026-11-11T00:00:00Z',
			updated_at: '2026-11-11T00:00:00Z',
			is_anonymous: false,
			...userOver
		},
		email_data: {
			token: '123456',
			token_hash: 'pkce_test-token-hash',
			redirect_to: 'https://labelkit.co/auth/callback',
			email_action_type: type,
			site_url: 'https://efalpthvvmvpaikuxymd.supabase.co/auth/v1',
			token_new: '',
			token_hash_new: '',
			...data
		}
	});
}

function signed(body: string, opts: { secret?: string; id?: string; at?: number } = {}) {
	const id = opts.id ?? 'msg_1';
	const ts = Math.floor((opts.at ?? NOW) / 1000);
	const sig = signHook(hookKey(opts.secret ?? SECRET)!, id, ts, body);
	return new Request('https://labelkit.co/api/auth/send-email', {
		method: 'POST',
		headers: {
			'content-type': 'application/json',
			'webhook-id': id,
			'webhook-timestamp': String(ts),
			'webhook-signature': `v1,${sig}`
		},
		body
	});
}

const CONFIG: HookConfig = {
	hookSecret: SECRET,
	keys: { epsilon: 'fake-key-epsilon', labelkit: 'fake-key-labelkit' },
	epsilonOrgId: EPSILON,
	supabaseUrl: 'https://efalpthvvmvpaikuxymd.supabase.co',
	siteUrl: 'https://labelkit.co'
};

function setup(
	orgs: string[] | Error = [],
	config: Partial<HookConfig> = {},
	resend?: (url: string, init: RequestInit) => Response | Promise<Response>,
	opts: { clock?: () => number; lookup?: () => Promise<string[]> } = {}
) {
	const fetcher = vi.fn(
		async (url: string, init: RequestInit) =>
			(await resend?.(url, init)) ?? Response.json({ id: 'email_1' })
	);
	const memberOrgIds = vi.fn(async () => {
		if (opts.lookup) return opts.lookup();
		if (orgs instanceof Error) throw orgs;
		return orgs;
	});
	const logs: Record<string, unknown>[] = [];
	const run = (req: Request) =>
		handleSendEmailHook(req, {
			config: { ...CONFIG, ...config },
			memberOrgIds,
			confirmedMemberOrgIds: memberOrgIds,
			fetcher: fetcher as unknown as typeof fetch,
			now: opts.clock ?? (() => NOW),
			log: (l) => logs.push(l)
		});
	const sent = () =>
		fetcher.mock.calls.map((call) => {
			const [, init] = call as unknown as [string, RequestInit];
			const headers = init.headers as Record<string, string>;
			return {
				auth: headers.authorization,
				idem: headers['idempotency-key'],
				body: JSON.parse(init.body as string)
			};
		});
	return { run, fetcher, memberOrgIds, logs, sent };
}

describe('Send Email hook', () => {
	it('Epsilon staff: sends from auth.epsilonrecords.com with the Epsilon key', async () => {
		const t = setup([EPSILON]);
		const res = await t.run(signed(payload()));
		expect(res.status).toBe(200);
		expect(await res.json()).toEqual({});
		expect(t.memberOrgIds).toHaveBeenCalledWith(USER);
		const [mail] = t.sent();
		expect(mail.auth).toBe('Bearer fake-key-epsilon');
		expect(mail.body.from).toBe('Epsilon Records <no-reply@auth.epsilonrecords.com>');
		expect(mail.body.to).toEqual(['staff@example.test']);
		expect(mail.idem).toBe('msg_1:0');
	});

	it('another label’s member: sends from auth.labelkit.co with the LabelKit key', async () => {
		const t = setup([OTHER]);
		expect((await t.run(signed(payload()))).status).toBe(200);
		const [mail] = t.sent();
		expect(mail.auth).toBe('Bearer fake-key-labelkit');
		expect(mail.body.from).toBe('LabelKit <no-reply@auth.labelkit.co>');
	});

	it('an invite to Epsilon for a new address sends from auth.epsilonrecords.com', async () => {
		const t = setup([]);
		const body = payload('invite', {
			invited_org_name: 'Epsilon Records',
			invited_org_id: EPSILON
		});
		expect((await t.run(signed(body))).status).toBe(200);
		const [mail] = t.sent();
		expect(mail.body.from).toContain('auth.epsilonrecords.com');
		expect(mail.body.subject).toBe("You're invited to Epsilon Records on LabelKit");
		expect(mail.body.html).toContain(
			'https://labelkit.co/auth/confirm?token_hash=pkce_test-token-hash'
		);
	});

	it('binds the inviting account to the recipient and label and keeps it out of sign-in, subject and logs', async () => {
		const email = 'owner@example.test';
		const metadata = {
			invited_org_id: OTHER,
			invited_by_email: email,
			invited_by_proof: inviterProof(SECRET, 'staff@example.test', OTHER, email)
		};
		const t = setup();
		expect((await t.run(signed(payload('invite', metadata)))).status).toBe(200);
		const body = t.sent()[0].body;
		for (const copy of [body.html, body.text]) expect(copy).toContain('Inviting account: ' + email);
		expect(JSON.stringify([body.subject, t.logs])).not.toContain(email);
		for (const altered of [
			{ invited_by_email: 'other@example.test' },
			{ invited_org_id: EPSILON },
			{ invited_by_proof: undefined },
			{ invited_by_proof: inviterProof(SECRET, 'different@example.test', OTHER, email) }
		]) {
			expect((await t.run(signed(payload('invite', { ...metadata, ...altered })))).status).toBe(
				400
			);
		}
		expect(t.sent()).toHaveLength(1);
		await t.run(signed(payload('magiclink', metadata)));
		expect(JSON.stringify(t.sent()[1].body)).not.toContain(email);
	});

	it('Epsilon and another org: a sign-in link comes from auth.epsilonrecords.com', async () => {
		const t = setup([OTHER, EPSILON]);
		await t.run(signed(payload()));
		expect(t.sent()[0].auth).toBe('Bearer fake-key-epsilon');
		expect(t.sent()[0].body.from).toContain('auth.epsilonrecords.com');
	});

	it('email changed notice: sent to old_email, never to the new address', async () => {
		const t = setup([OTHER]);
		const body = payload(
			'email_changed_notification',
			{},
			{ old_email: 'old@example.test' },
			{ email: 'new@example.test' }
		);
		expect((await t.run(signed(body))).status).toBe(200);
		expect(t.sent().map((m) => m.body.to)).toEqual([['old@example.test']]);
	});

	it('email changed notice without old_email: refused, nothing sent', async () => {
		const t = setup([OTHER]);
		const body = payload('email_changed_notification', {}, {}, { email: 'new@example.test' });
		expect((await t.run(signed(body))).status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
		expect(t.logs.at(-1)).toMatchObject({ outcome: 'unsupported' });
	});

	const secureChange = () =>
		payload(
			'email_change',
			{},
			{ token_hash: 'hash-for-new', token_hash_new: 'hash-for-current' },
			{ new_email: 'new@example.test' }
		);

	it('secure email change: both emails go out at once, each with its own idempotency key', async () => {
		let started = 0;
		let bothStarted!: () => void;
		const both = new Promise<void>((resolve) => (bothStarted = resolve));
		const t = setup([OTHER], {}, async () => {
			if (++started === 2) bothStarted();
			// One after the other, the first call would wait here until the test times out.
			await both;
			return Response.json({ id: `email_${started}` });
		});
		const res = await t.run(signed(secureChange()));
		expect(res.status).toBe(200);
		const sent = t.sent();
		expect(sent.map((m) => m.idem)).toEqual(['msg_1:0', 'msg_1:1']);
		expect(sent.map((m) => m.body.to)).toEqual([['staff@example.test'], ['new@example.test']]);
	});

	it('secure email change: fails closed if either email is refused', async () => {
		const t = setup([OTHER], {}, (_url, init) =>
			JSON.parse(init.body as string).to[0] === 'new@example.test'
				? Response.json({ name: 'validation_error' }, { status: 422 })
				: Response.json({ id: 'email_1' })
		);
		const res = await t.run(signed(secureChange()));
		expect(res.status).toBe(502);
		expect(t.fetcher).toHaveBeenCalledTimes(2);
		expect(t.logs.at(-1)).toMatchObject({ outcome: 'send_failed', sent: 1, of: 2 });
	});

	it('sends share one deadline with the lookup: a slow lookup leaves the sends only the rest', async () => {
		let now = NOW;
		const t = setup(
			[OTHER],
			{},
			(_url, init) =>
				new Promise<Response>((_, reject) => {
					const signal = init.signal as AbortSignal;
					signal.addEventListener('abort', () => reject(signal.reason));
				}),
			{
				clock: () => now,
				lookup: async () => {
					now += HOOK_BUDGET_MS - 50; // the lookup took all but 50 ms of the budget
					return [OTHER];
				}
			}
		);
		const started = Date.now();
		const res = await t.run(signed(secureChange()));
		expect(Date.now() - started).toBeLessThan(1500);
		expect(res.status).toBe(502);
		expect(t.fetcher).toHaveBeenCalledTimes(2);
		expect(t.logs.at(-1)).toMatchObject({ outcome: 'send_failed', reason: 'timeout', sent: 0 });
	});

	it('a lookup that outlasts the budget fails closed without sending', async () => {
		let now = NOW;
		const t = setup([OTHER], {}, undefined, {
			clock: () => now,
			lookup: () => {
				now += HOOK_BUDGET_MS - 30;
				return new Promise<string[]>(() => {}); // never answers
			}
		});
		const res = await t.run(signed(payload()));
		expect(res.status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
		expect(t.logs.at(-1)).toMatchObject({ outcome: 'lookup_failed' });
	});

	it('no budget left after the lookup: nothing is sent', async () => {
		let now = NOW;
		const t = setup([OTHER], {}, undefined, {
			clock: () => now,
			lookup: async () => {
				now += HOOK_BUDGET_MS + 1;
				return [OTHER];
			}
		});
		// The lookup's own answer arrives, but past the deadline.
		const res = await t.run(signed(payload()));
		expect(res.status).toBeGreaterThanOrEqual(500);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('a request body that stalls past the budget fails closed without a lookup or send', async () => {
		vi.useFakeTimers();
		try {
			const t = setup([OTHER]);
			const stalled = new Request('https://labelkit.co/api/auth/send-email', {
				method: 'POST',
				body: new ReadableStream({ start() {} }), // never sends a byte or closes
				// @ts-expect-error duplex is required by undici for a streamed body
				duplex: 'half'
			});
			const pending = t.run(stalled);
			await vi.advanceTimersByTimeAsync(HOOK_BUDGET_MS + 1);
			const res = await pending;
			expect(res.status).toBe(500);
			expect(t.memberOrgIds).not.toHaveBeenCalled();
			expect(t.fetcher).not.toHaveBeenCalled();
			expect(t.logs.at(-1)).toMatchObject({ outcome: 'body_read_failed' });
		} finally {
			vi.useRealTimers();
		}
	});

	it('rejects a bad signature before any lookup or send', async () => {
		const t = setup([EPSILON]);
		const other = randomHookSecret();
		const res = await t.run(signed(payload(), { secret: other }));
		expect(res.status).toBe(401);
		expect(await res.json()).toMatchObject({ error: { http_code: 401 } });
		expect(t.memberOrgIds).not.toHaveBeenCalled();
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('rejects a replay older than five minutes', async () => {
		const t = setup([EPSILON]);
		const res = await t.run(signed(payload(), { at: NOW - 301_000 }));
		expect(res.status).toBe(401);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('rejects a body changed after signing', async () => {
		const t = setup([EPSILON]);
		const req = signed(payload());
		const tampered = new Request(req.url, {
			method: 'POST',
			headers: req.headers,
			body: payload('magiclink').replace('staff@example.test', 'attacker@example.test')
		});
		expect((await t.run(tampered)).status).toBe(401);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('fails closed without the hook secret', async () => {
		const t = setup([EPSILON], { hookSecret: undefined });
		const res = await t.run(signed(payload()));
		expect(res.status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('fails closed without the chosen sender’s key: never falls back to the other domain', async () => {
		const t = setup([EPSILON], { keys: { epsilon: undefined, labelkit: 'fake-key-labelkit' } });
		const res = await t.run(signed(payload()));
		expect(res.status).toBe(500);
		expect((await res.json()).error.message).toContain('auth.epsilonrecords.com');
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('fails closed without Epsilon’s org id, rather than sending staff LabelKit mail', async () => {
		const t = setup([EPSILON], { epsilonOrgId: undefined });
		expect((await t.run(signed(payload()))).status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('fails closed when the membership lookup fails', async () => {
		const t = setup(new Error('db down'));
		expect((await t.run(signed(payload()))).status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('fails closed when Resend refuses, and passes a rate limit through as 429', async () => {
		const t = setup([OTHER], {}, () =>
			Response.json({ name: 'rate_limit_exceeded' }, { status: 429 })
		);
		const res = await t.run(signed(payload()));
		expect(res.status).toBe(502);
		expect((await res.json()).error.http_code).toBe(429);
		expect(t.fetcher).toHaveBeenCalledTimes(1);
		const failed = setup([OTHER], {}, () =>
			Response.json({ name: 'validation_error' }, { status: 422 })
		);
		const res2 = await failed.run(signed(payload()));
		expect(res2.status).toBe(502);
		expect((await res2.json()).error.http_code).toBe(500);
		expect(failed.fetcher).toHaveBeenCalledTimes(1);
	});

	it('fails closed on an unknown email type', async () => {
		const t = setup([OTHER]);
		expect((await t.run(signed(payload('brand_new_type')))).status).toBe(500);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('rejects a malformed payload even when correctly signed', async () => {
		const t = setup([OTHER]);
		expect((await t.run(signed('{"user":{}}'))).status).toBe(400);
		expect(t.fetcher).not.toHaveBeenCalled();
	});

	it('never logs the address or the token', async () => {
		const t = setup([OTHER]);
		await t.run(signed(payload()));
		const out = JSON.stringify(t.logs);
		expect(out).not.toContain('staff@example.test');
		expect(out).not.toContain('pkce_test-token-hash');
		expect(out).not.toContain('123456"');
		expect(t.logs.at(-1)).toMatchObject({ outcome: 'sent', sender: 'auth.labelkit.co' });
	});
});
