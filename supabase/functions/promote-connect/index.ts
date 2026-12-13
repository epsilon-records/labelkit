/**
 * Promote: connecting a label's Instagram or TikTok account (knowledge labelkit 0070).
 *
 *   POST /promote-connect           { org, platform }  with the user's LabelKit token
 *        → { url }: the platform's sign-in page, which the Mac app opens in the browser.
 *   GET  /promote-connect/callback  ?code&state         the platform sends the browser back here;
 *        the token goes into Vault (promote_store_account) and the page says it can be closed.
 *
 * Only a label's owner may connect an account. JWT checking is off for this function in
 * config.toml because the callback comes from the platform, not from LabelKit; the start route
 * checks the user's token itself.
 */
import { appConfig, must, publishableKey, serviceKey } from '../_shared/config.ts';
import { rpc, userId } from '../_shared/db.ts';
import {
	authorizeUrl,
	connect,
	PromoteError,
	signState,
	verifyState,
	type Platform
} from '../_shared/promote.ts';

const env = { get: (name: string) => Deno.env.get(name) };
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

const reply = (status: number, body: unknown) =>
	new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const page = (status: number, title: string, text: string) =>
	new Response(
		`<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">` +
			`<title>LabelKit</title><body style="font-family:system-ui;max-width:32rem;margin:4rem auto;padding:0 1rem">` +
			`<h1>${escape(title)}</h1><p>${escape(text)}</p></body>`,
		{ status, headers: { 'Content-Type': 'text/html; charset=utf-8' } }
	);

function escape(text: string): string {
	return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

async function start(request: Request): Promise<Response> {
	const token = request.headers.get('Authorization')?.replace(/^Bearer\s+/i, '');
	if (!token) return reply(401, { error: 'sign in to LabelKit first' });
	const body = (await request.json().catch(() => ({}))) as { org?: string; platform?: string };
	const platform = body.platform as Platform;
	if (!body.org || !UUID.test(body.org) || (platform !== 'instagram' && platform !== 'tiktok')) {
		return reply(400, { error: 'org and platform (instagram or tiktok) are required' });
	}
	const asUser = {
		url: must(env, 'SUPABASE_URL'),
		key: publishableKey(env),
		userToken: token,
		fetch
	};
	const user = await userId(asUser);
	if (!user) return reply(401, { error: 'sign in to LabelKit again' });
	if (!(await rpc<boolean>(asUser, 'promote_can_connect', { p_org: body.org }))) {
		return reply(403, { error: 'only a label owner can connect accounts' });
	}
	const state = await signState(
		{
			org: body.org,
			user,
			platform,
			exp: Math.floor(Date.now() / 1000) + 900,
			nonce: crypto.randomUUID()
		},
		must(env, 'PROMOTE_STATE_SECRET')
	);
	return reply(200, { url: authorizeUrl(platform, appConfig(env), state) });
}

async function callback(url: URL): Promise<Response> {
	if (url.searchParams.get('error')) {
		return page(
			400,
			'Not connected',
			'The account was not connected. You can close this window and try again from LabelKit.'
		);
	}
	const code = url.searchParams.get('code');
	const rawState = url.searchParams.get('state');
	if (!code || !rawState)
		return page(400, 'Not connected', 'This link is missing its sign-in code.');
	const state = await verifyState(rawState, must(env, 'PROMOTE_STATE_SECRET'));
	const connected = await connect(state.platform, appConfig(env), code, fetch);
	const asService = { url: must(env, 'SUPABASE_URL'), key: serviceKey(env), fetch };
	await rpc(asService, 'promote_store_account', {
		p_org: state.org,
		p_platform: state.platform,
		p_external_id: connected.externalId,
		p_handle: connected.handle,
		p_token: connected.token,
		p_expires_at: new Date(connected.token.expires_at * 1000).toISOString(),
		p_connected_by: state.user
	});
	const name = state.platform === 'instagram' ? 'Instagram' : 'TikTok';
	return page(
		200,
		`${name} connected`,
		`${connected.handle || 'The account'} is connected to LabelKit. You can close this window.`
	);
}

Deno.serve(async (request) => {
	const url = new URL(request.url);
	try {
		if (request.method === 'GET' && url.pathname.endsWith('/callback')) return await callback(url);
		if (request.method === 'POST') return await start(request);
		return reply(405, { error: 'method not allowed' });
	} catch (error) {
		const known = error instanceof PromoteError;
		console.error('promote-connect', known ? error.message : error);
		const message = known ? error.message : 'something went wrong';
		return url.pathname.endsWith('/callback')
			? page(400, 'Not connected', message)
			: reply(known ? 400 : 500, { error: message });
	}
});
