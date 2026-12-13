/**
 * Promote (knowledge labelkit 0070): talking to Instagram and TikTok.
 *
 * Plain TypeScript with no Deno or Node imports, so the Supabase functions and the unit tests
 * (src/lib/promote/platforms.test.ts) run the same code. Network calls go through the `fetch`
 * passed in, never the global one, so tests can answer for the platforms.
 *
 * Instagram: the Instagram API with Instagram Login (graph.instagram.com). A post is a container
 * that Instagram fetches from a public URL, processes, and then publishes.
 * TikTok: the Content Posting API, Direct Post with FILE_UPLOAD (PULL_FROM_URL needs a verified
 * domain, which a Supabase signed URL is not). Until TikTok audits the app, posts can only be
 * private (SELF_ONLY).
 */

export type Platform = 'instagram' | 'tiktok';
export type Kind = 'reel' | 'image' | 'video';
export type Fetch = (input: string, init?: RequestInit) => Promise<Response>;

export const IG_GRAPH = 'https://graph.instagram.com/v25.0';
export const TIKTOK_API = 'https://open.tiktokapis.com/v2';

export interface AppConfig {
	instagramClientId?: string;
	instagramClientSecret?: string;
	tiktokClientKey?: string;
	tiktokClientSecret?: string;
	redirectUri: string;
	/** True once TikTok has audited the app; until then every TikTok post is private. */
	tiktokAudited: boolean;
}

/** What is kept in Vault for an account. Times are Unix seconds. */
export interface StoredToken {
	access_token: string;
	expires_at: number;
	refresh_token?: string;
	refresh_expires_at?: number;
	/** When the token was issued or last refreshed; Instagram refuses a refresh in the first 24 h. */
	issued_at: number;
}

export interface Connected {
	externalId: string;
	handle: string;
	token: StoredToken;
}

/** A failure to record on the post. `reconnect` means the account's token is no good any more. */
export class PromoteError extends Error {
	constructor(
		message: string,
		readonly reconnect = false
	) {
		super(message);
		this.name = 'PromoteError';
	}
}

export const INSTAGRAM_SCOPES = ['instagram_business_basic', 'instagram_business_content_publish'];
export const TIKTOK_SCOPES = ['user.info.basic', 'user.info.profile', 'video.publish'];

function need(value: string | undefined, name: string): string {
	if (!value) throw new PromoteError(`${name} is not set`);
	return value;
}

export function authorizeUrl(platform: Platform, cfg: AppConfig, state: string): string {
	if (platform === 'instagram') {
		const url = new URL('https://www.instagram.com/oauth/authorize');
		url.searchParams.set('client_id', need(cfg.instagramClientId, 'PROMOTE_INSTAGRAM_CLIENT_ID'));
		url.searchParams.set('redirect_uri', cfg.redirectUri);
		url.searchParams.set('response_type', 'code');
		url.searchParams.set('scope', INSTAGRAM_SCOPES.join(','));
		url.searchParams.set('state', state);
		return url.toString();
	}
	const url = new URL('https://www.tiktok.com/v2/auth/authorize/');
	url.searchParams.set('client_key', need(cfg.tiktokClientKey, 'PROMOTE_TIKTOK_CLIENT_KEY'));
	url.searchParams.set('redirect_uri', cfg.redirectUri);
	url.searchParams.set('response_type', 'code');
	url.searchParams.set('scope', TIKTOK_SCOPES.join(','));
	url.searchParams.set('state', state);
	return url.toString();
}

async function json(response: Response, what: string): Promise<Record<string, unknown>> {
	const text = await response.text();
	let body: Record<string, unknown>;
	try {
		body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
	} catch {
		throw new PromoteError(`${what}: answered ${response.status} with a body that is not JSON`);
	}
	if (!response.ok)
		throw new PromoteError(
			`${what}: ${platformMessage(body) ?? response.status}`,
			isAuthFailure(body)
		);
	// TikTok answers 200 with { error: { code } } and code 'ok' when nothing went wrong.
	const error = body.error as Record<string, unknown> | undefined;
	if (error && typeof error === 'object' && typeof error.code === 'string' && error.code !== 'ok') {
		throw new PromoteError(`${what}: ${platformMessage(body)}`, isAuthFailure(body));
	}
	return body;
}

/** The platform's own words for an error, from either API's error shape. */
function platformMessage(body: Record<string, unknown>): string | undefined {
	const error = body.error as Record<string, unknown> | string | undefined;
	if (typeof error === 'string') return String(body.error_description ?? error);
	if (error && typeof error === 'object') {
		const message = error.message ?? error.error_user_msg;
		const code = error.code;
		if (message && code && code !== 'ok') return `${message} (${code})`;
		if (message && !code) return String(message);
	}
	return undefined;
}

/** Instagram's code 190 and TikTok's token errors mean the account has to be connected again. */
function isAuthFailure(body: Record<string, unknown>): boolean {
	const error = body.error as Record<string, unknown> | string | undefined;
	if (typeof error === 'string') return error === 'invalid_grant';
	if (!error || typeof error !== 'object') return false;
	return (
		error.code === 190 ||
		error.code === 'access_token_invalid' ||
		error.code === 'scope_not_authorized'
	);
}

const now = () => Math.floor(Date.now() / 1000);

/** Exchanges the code from the platform's sign-in page for a long-lived token and the account. */
export async function connect(
	platform: Platform,
	cfg: AppConfig,
	code: string,
	fetch: Fetch
): Promise<Connected> {
	if (platform === 'instagram') {
		const form = new URLSearchParams({
			client_id: need(cfg.instagramClientId, 'PROMOTE_INSTAGRAM_CLIENT_ID'),
			client_secret: need(cfg.instagramClientSecret, 'PROMOTE_INSTAGRAM_CLIENT_SECRET'),
			grant_type: 'authorization_code',
			redirect_uri: cfg.redirectUri,
			code
		});
		const short = await json(
			await fetch('https://api.instagram.com/oauth/access_token', { method: 'POST', body: form }),
			'Instagram sign-in'
		);
		// The answer has been both a bare object and { data: [ … ] }.
		const first = (Array.isArray(short.data) ? short.data[0] : short) as Record<string, unknown>;
		const shortToken = String(first?.access_token ?? '');
		if (!shortToken) throw new PromoteError('Instagram sign-in: no token in the answer');
		const long = await json(
			await fetch(
				`https://graph.instagram.com/access_token?${new URLSearchParams({
					grant_type: 'ig_exchange_token',
					client_secret: need(cfg.instagramClientSecret, 'PROMOTE_INSTAGRAM_CLIENT_SECRET'),
					access_token: shortToken
				})}`
			),
			'Instagram long-lived token'
		);
		const token: StoredToken = {
			access_token: String(long.access_token),
			expires_at: now() + Number(long.expires_in ?? 0),
			issued_at: now()
		};
		const me = await json(
			await fetch(
				`${IG_GRAPH}/me?${new URLSearchParams({ fields: 'user_id,username', access_token: token.access_token })}`
			),
			'Instagram account'
		);
		return { externalId: String(me.user_id ?? me.id), handle: String(me.username ?? ''), token };
	}
	const form = new URLSearchParams({
		client_key: need(cfg.tiktokClientKey, 'PROMOTE_TIKTOK_CLIENT_KEY'),
		client_secret: need(cfg.tiktokClientSecret, 'PROMOTE_TIKTOK_CLIENT_SECRET'),
		code,
		grant_type: 'authorization_code',
		redirect_uri: cfg.redirectUri
	});
	const body = await json(
		await fetch(`${TIKTOK_API}/oauth/token/`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
			body: form
		}),
		'TikTok sign-in'
	);
	if (body.error) throw new PromoteError(`TikTok sign-in: ${platformMessage(body)}`);
	const token = tiktokToken(body);
	const info = await json(
		await fetch(`${TIKTOK_API}/user/info/?fields=open_id,display_name,username`, {
			headers: { Authorization: `Bearer ${token.access_token}` }
		}),
		'TikTok account'
	);
	const user = ((info.data as Record<string, unknown>)?.user ?? {}) as Record<string, unknown>;
	// The username makes the post links; the display name is only a fallback for the label.
	return {
		externalId: String(user.open_id ?? body.open_id),
		handle: String(user.username || user.display_name || ''),
		token
	};
}

function tiktokToken(body: Record<string, unknown>): StoredToken {
	return {
		access_token: String(body.access_token),
		expires_at: now() + Number(body.expires_in ?? 0),
		refresh_token: String(body.refresh_token),
		refresh_expires_at: now() + Number(body.refresh_expires_in ?? 0),
		issued_at: now()
	};
}

/**
 * Returns a token good for the next few minutes, refreshing it if needed, and whether it changed
 * (so the caller stores it). Instagram tokens last 60 days and are refreshed in their last week;
 * TikTok access tokens last a day and are refreshed with the refresh token.
 */
export async function freshToken(
	platform: Platform,
	cfg: AppConfig,
	token: StoredToken,
	fetch: Fetch,
	at = now()
): Promise<{ token: StoredToken; changed: boolean }> {
	if (platform === 'instagram') {
		if (token.expires_at <= at) throw new PromoteError('the Instagram token has expired', true);
		const weekLeft = token.expires_at - at < 7 * 86400;
		const dayOld = at - token.issued_at >= 86400;
		if (!weekLeft || !dayOld) return { token, changed: false };
		const body = await json(
			await fetch(
				`https://graph.instagram.com/refresh_access_token?${new URLSearchParams({
					grant_type: 'ig_refresh_token',
					access_token: token.access_token
				})}`
			),
			'Instagram token refresh'
		);
		return {
			token: {
				access_token: String(body.access_token),
				expires_at: at + Number(body.expires_in ?? 0),
				issued_at: at
			},
			changed: true
		};
	}
	if (token.expires_at - at > 300) return { token, changed: false };
	if (!token.refresh_token || (token.refresh_expires_at ?? 0) <= at) {
		throw new PromoteError('the TikTok sign-in has expired', true);
	}
	const body = await json(
		await fetch(`${TIKTOK_API}/oauth/token/`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
			body: new URLSearchParams({
				client_key: need(cfg.tiktokClientKey, 'PROMOTE_TIKTOK_CLIENT_KEY'),
				client_secret: need(cfg.tiktokClientSecret, 'PROMOTE_TIKTOK_CLIENT_SECRET'),
				grant_type: 'refresh_token',
				refresh_token: token.refresh_token
			})
		}),
		'TikTok token refresh'
	);
	if (body.error) throw new PromoteError(`TikTok token refresh: ${platformMessage(body)}`, true);
	return { token: tiktokToken(body), changed: true };
}

/** How TikTok wants a file cut: under 5 MB whole, up to 64 MB whole, beyond that 32 MB chunks with
 * the remainder folded into the last one (TikTok's media transfer guide: count = floor). */
export function tiktokChunks(size: number): {
	chunkSize: number;
	count: number;
	ranges: [number, number][];
} {
	if (!Number.isInteger(size) || size <= 0) throw new PromoteError('the video is empty');
	const MB = 1024 * 1024;
	const chunkSize = size <= 64 * MB ? size : 32 * MB;
	const count = Math.floor(size / chunkSize);
	if (count > 1000) throw new PromoteError('the video is too large for TikTok');
	const ranges: [number, number][] = [];
	for (let i = 0; i < count; i++) {
		const start = i * chunkSize;
		const end = i === count - 1 ? size - 1 : start + chunkSize - 1;
		ranges.push([start, end]);
	}
	return { chunkSize, count, ranges };
}

export interface PostInput {
	kind: Kind;
	caption: string;
	/** Instagram fetches the media itself from this public (signed) URL. */
	mediaUrl: () => Promise<string>;
	/** TikTok gets the bytes uploaded, one chunk at a time so a large video never sits in memory. */
	mediaSize: () => Promise<number>;
	mediaRange: (start: number, end: number) => Promise<Uint8Array<ArrayBuffer>>;
	contentType: string;
	pendingRef: string | null;
	handle: string;
}

export type Step =
	| { state: 'published'; postId: string | null; permalink: string | null }
	| { state: 'pending'; ref: string }
	| { state: 'failed'; error: string };

export interface StepOptions {
	fetch: Fetch;
	sleep: (ms: number) => Promise<void>;
	/** How long to wait in this run for the platform to finish before leaving it for the next run. */
	waitMs: number;
	/** Records the platform's reference for the post as soon as there is one, before anything else
	 * can fail, so a later run checks on it instead of posting again. Throws if the run lost its
	 * claim on the post. */
	onRef: (ref: string) => Promise<void>;
	/** Records that the publish call is about to be sent (as a new reference), so no later run sends
	 * it again; throws if the run no longer holds its claim. */
	beforePublish: (ref: string) => Promise<void>;
	now?: () => number;
}

/** The reference an Instagram container gets once its publish call has been sent. */
export const SENT = 'sent:';

/** A TikTok username, which is what a post link needs; a display name is not. */
const TIKTOK_USERNAME = /^[A-Za-z0-9._]{2,24}$/;

/** One run's worth of work on a post: start it, or check on it, and publish when it is ready. */
export async function step(
	platform: Platform,
	cfg: AppConfig,
	accountId: string,
	token: StoredToken,
	post: PostInput,
	opts: StepOptions
): Promise<Step> {
	return platform === 'instagram'
		? instagramStep(accountId, token, post, opts)
		: tiktokStep(cfg, token, post, opts);
}

/** Waits for `check` to return a result, until the run's budget is spent. Never starts a check
 * once the budget is gone. */
async function poll<T>(
	opts: StepOptions,
	started: number,
	check: () => Promise<T | null>,
	ref: string
) {
	const clock = opts.now ?? Date.now;
	const left = () => started + opts.waitMs - clock();
	for (;;) {
		// A positive budget already spent (setting up took it all): don't start a check. A budget
		// of zero means exactly one check.
		if (opts.waitMs > 0 && left() <= 0) return { state: 'pending', ref } as const;
		const result = await check();
		if (result !== null) return result;
		if (left() <= 0) return { state: 'pending', ref } as const;
		await opts.sleep(Math.min(5000, left()));
		if (left() <= 0) return { state: 'pending', ref } as const;
	}
}

async function instagramStep(
	igUser: string,
	token: StoredToken,
	post: PostInput,
	opts: StepOptions
): Promise<Step> {
	const started = (opts.now ?? Date.now)();
	const { fetch } = opts;
	const auth = { access_token: token.access_token };
	let container = post.pendingRef;
	if (!container) {
		const params = new URLSearchParams({ ...auth, caption: post.caption });
		if (post.kind === 'image') params.set('image_url', await post.mediaUrl());
		else if (post.kind === 'reel') {
			params.set('media_type', 'REELS');
			params.set('video_url', await post.mediaUrl());
		} else return { state: 'failed', error: 'Instagram takes reels and images' };
		const created = await json(
			await fetch(`${IG_GRAPH}/${igUser}/media`, { method: 'POST', body: params }),
			'Instagram container'
		);
		container = String(created.id);
		await opts.onRef(container);
	}
	// A container whose publish call went out but whose answer was lost: only its status can say.
	const sent = container.startsWith(SENT);
	const ref = sent ? container.slice(SENT.length) : container;
	const ready = await poll<Step | 'go'>(
		opts,
		started,
		async () => {
			const status = await json(
				await fetch(
					`${IG_GRAPH}/${ref}?${new URLSearchParams({ ...auth, fields: 'status_code,status' })}`
				),
				'Instagram container status'
			);
			const code = String(status.status_code);
			if (code === 'FINISHED') {
				if (!sent) return 'go';
				// Sent before, not shown as published: maybe still on its way. Never send it twice.
				return null;
			}
			// Published by an earlier run whose result was not recorded: done, not a failure.
			if (code === 'PUBLISHED') return { state: 'published', postId: null, permalink: null };
			if (code === 'ERROR' || code === 'EXPIRED') {
				return {
					state: 'failed',
					error: `Instagram could not process the media (${code}${status.status ? `: ${status.status}` : ''})`
				};
			}
			return null;
		},
		container
	);
	if (ready !== 'go') return ready;
	await opts.beforePublish(`${SENT}${ref}`);
	const published = await json(
		await fetch(`${IG_GRAPH}/${igUser}/media_publish`, {
			method: 'POST',
			body: new URLSearchParams({ ...auth, creation_id: ref })
		}),
		'Instagram publish'
	);
	const mediaId = String(published.id);
	let permalink: string | null = null;
	try {
		const media = await json(
			await fetch(
				`${IG_GRAPH}/${mediaId}?${new URLSearchParams({ ...auth, fields: 'permalink' })}`
			),
			'Instagram permalink'
		);
		permalink = media.permalink ? String(media.permalink) : null;
	} catch {
		// Published is published; the link is a nicety.
	}
	return { state: 'published', postId: mediaId, permalink };
}

async function tiktokStep(
	cfg: AppConfig,
	token: StoredToken,
	post: PostInput,
	opts: StepOptions
): Promise<Step> {
	const started = (opts.now ?? Date.now)();
	const { fetch } = opts;
	const headers = {
		Authorization: `Bearer ${token.access_token}`,
		'Content-Type': 'application/json; charset=UTF-8'
	};
	let publishId = post.pendingRef;
	if (!publishId) {
		if (post.kind !== 'video') return { state: 'failed', error: 'TikTok takes videos' };
		const creator = await json(
			await fetch(`${TIKTOK_API}/post/publish/creator_info/query/`, { method: 'POST', headers }),
			'TikTok creator info'
		);
		const options = ((creator.data as Record<string, unknown>)?.privacy_level_options ??
			[]) as string[];
		const privacy =
			cfg.tiktokAudited && options.includes('PUBLIC_TO_EVERYONE')
				? 'PUBLIC_TO_EVERYONE'
				: 'SELF_ONLY';
		if (!options.includes(privacy)) {
			return { state: 'failed', error: `TikTok does not offer ${privacy} for this account` };
		}
		const size = await post.mediaSize();
		const plan = tiktokChunks(size);
		const init = await json(
			await fetch(`${TIKTOK_API}/post/publish/video/init/`, {
				method: 'POST',
				headers,
				body: JSON.stringify({
					post_info: { title: post.caption, privacy_level: privacy },
					source_info: {
						source: 'FILE_UPLOAD',
						video_size: size,
						chunk_size: plan.chunkSize,
						total_chunk_count: plan.count
					}
				})
			}),
			'TikTok upload'
		);
		const data = (init.data ?? {}) as Record<string, unknown>;
		publishId = String(data.publish_id);
		await opts.onRef(publishId);
		const uploadUrl = String(data.upload_url);
		for (const [i, [start, end]] of plan.ranges.entries()) {
			const last = i === plan.ranges.length - 1;
			let response: Response;
			try {
				response = await fetch(uploadUrl, {
					method: 'PUT',
					headers: {
						'Content-Type': post.contentType,
						'Content-Length': String(end - start + 1),
						'Content-Range': `bytes ${start}-${end}/${size}`
					},
					body: await post.mediaRange(start, end)
				});
			} catch (error) {
				// Before the last part TikTok can't have a whole video, so trying again is safe. The
				// last part may have arrived: only the status can say.
				if (last) return { state: 'pending', ref: publishId };
				return { state: 'failed', error: `the upload to TikTok broke off (${String(error)})` };
			}
			if (!response.ok && response.status !== 206) {
				if (last) return { state: 'pending', ref: publishId };
				return { state: 'failed', error: `TikTok refused part of the upload (${response.status})` };
			}
		}
	}
	const ref = publishId;
	return poll<Step>(
		opts,
		started,
		async () => {
			const status = await json(
				await fetch(`${TIKTOK_API}/post/publish/status/fetch/`, {
					method: 'POST',
					headers,
					body: JSON.stringify({ publish_id: ref })
				}),
				'TikTok status'
			);
			const data = (status.data ?? {}) as Record<string, unknown>;
			if (data.status === 'PUBLISH_COMPLETE') {
				// Spelled this way in TikTok's API. Present only once a public post passes moderation.
				const ids = (data.publicaly_available_post_id ?? []) as (string | number)[];
				const id = ids.length ? String(ids[0]) : null;
				return {
					state: 'published',
					postId: id ?? ref,
					permalink:
						id && TIKTOK_USERNAME.test(post.handle)
							? `https://www.tiktok.com/@${post.handle}/video/${id}`
							: null
				};
			}
			if (data.status === 'FAILED')
				return { state: 'failed', error: `TikTok: ${data.fail_reason ?? 'failed'}` };
			return null;
		},
		ref
	);
}

/** Signs the round trip through a platform's sign-in page, so the callback knows who asked and for
 * which label, and that the request came from us. */
export interface ConnectState {
	org: string;
	user: string;
	platform: Platform;
	exp: number;
	nonce: string;
}

const enc = new TextEncoder();
const b64url = (bytes: Uint8Array) =>
	btoa(String.fromCharCode(...bytes))
		.replace(/\+/g, '-')
		.replace(/\//g, '_')
		.replace(/=+$/, '');
const fromB64url = (text: string) =>
	Uint8Array.from(atob(text.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));

async function hmac(secret: string, data: string): Promise<Uint8Array> {
	const key = await crypto.subtle.importKey(
		'raw',
		enc.encode(secret),
		{ name: 'HMAC', hash: 'SHA-256' },
		false,
		['sign']
	);
	return new Uint8Array(await crypto.subtle.sign('HMAC', key, enc.encode(data)));
}

export async function signState(state: ConnectState, secret: string): Promise<string> {
	if (secret.length < 32)
		throw new PromoteError('PROMOTE_STATE_SECRET must be at least 32 characters');
	const body = b64url(enc.encode(JSON.stringify(state)));
	return `${body}.${b64url(await hmac(secret, body))}`;
}

export async function verifyState(
	value: string,
	secret: string,
	at = now()
): Promise<ConnectState> {
	const [body, sig] = value.split('.');
	if (!body || !sig) throw new PromoteError('the sign-in link is not valid');
	const expected = await hmac(secret, body);
	const given = fromB64url(sig);
	let diff = given.length ^ expected.length;
	for (let i = 0; i < Math.min(given.length, expected.length); i++) diff |= given[i] ^ expected[i];
	if (diff !== 0) throw new PromoteError('the sign-in link is not valid');
	const state = JSON.parse(new TextDecoder().decode(fromB64url(body))) as ConnectState;
	if (state.exp < at)
		throw new PromoteError('the sign-in link has expired; start again from LabelKit');
	return state;
}
