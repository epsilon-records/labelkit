/**
 * Promote: the publisher (knowledge labelkit 0070). A scheduled call every minute (see
 * docs/promote.md) runs it. It claims one post at a time, does one step of work on it (start it,
 * check on it, publish it), and stops claiming once its time budget is used, so it ends well
 * inside the function's time limit. Afterwards it deletes the media of labels that were purged.
 *
 * Called with the x-promote-secret header (PROMOTE_CRON_SECRET), never by users. JWT checking is
 * off for this function in config.toml for that reason.
 */
import { appConfig, must, serviceKey } from '../_shared/config.ts';
import { range, removeFolder, rpc, select, signedUrl, size, type Supa } from '../_shared/db.ts';
import {
	freshToken,
	PromoteError,
	step,
	type Fetch,
	type Kind,
	type Platform,
	type Step,
	type StoredToken
} from '../_shared/promote.ts';

const env = { get: (name: string) => Deno.env.get(name) };
const GIVE_UP_MS = 30 * 60 * 1000;
// The function may run 150 s. A run claims a new post only in its first 20 s and gives a post at
// most 100 s of platform work (a TikTok upload included), which is also less than the 2 minutes
// after which claim_next hands a pending post to the next run. Database calls get 10 s each. Every
// call, cleanup's included, also stops at 140 s, which leaves the result of a post started by 20 s
// (and done by 120 s) time to be written. A result that is cut off anyway is not lost: the post
// keeps its reference and the next run checks it.
const CLAIM_WINDOW_MS = 20_000;
const POST_BUDGET_MS = 100_000;
const DB_TIMEOUT_MS = 10_000;
const RUN_DEADLINE_MS = 140_000;
const RESULT_RESERVE_MS = 25_000;
const MEDIA_PATH = /^[0-9a-f-]{36}\/[0-9a-f-]{36}\.(jpg|jpeg|mp4|mov)$/;

interface Post {
	id: string;
	org_id: string;
	account_id: string;
	kind: Kind;
	caption: string;
	media_path: string;
	pending_ref: string | null;
	pending_since: string | null;
	claim_token: string;
}

interface Account {
	id: string;
	org_id: string;
	platform: Platform;
	external_id: string;
	handle: string;
}

/** Every request gets its own deadline and, for platform calls, the post's, so nothing a post does
 * runs past its budget. Uploads get only the post's: a large part may take a while. */
function bounded(ms: number, ...limits: AbortSignal[]): Fetch {
	return (input, init) => {
		const signals = init?.method === 'PUT' ? limits : [AbortSignal.timeout(ms), ...limits];
		return fetch(input, { ...init, signal: AbortSignal.any(signals) });
	};
}

function sameSecret(a: string, b: string): boolean {
	if (a.length !== b.length) return false;
	let diff = 0;
	for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
	return diff === 0;
}

async function withRetries<T>(f: () => Promise<T>, tries = 2): Promise<T> {
	for (let i = 1; ; i++) {
		try {
			return await f();
		} catch (error) {
			if (i >= tries) throw error;
			await new Promise((resolve) => setTimeout(resolve, 500 * i));
		}
	}
}

async function token(db: Supa, account: string): Promise<{ token: StoredToken; revision: number }> {
	const stored = await rpc<{ token: StoredToken; revision: number } | null>(
		db,
		'promote_account_token',
		{
			p_account: account
		}
	);
	if (!stored) throw new PromoteError('the account has no token; connect it again', true);
	return stored;
}

async function work(db: Supa, post: Post, run: AbortSignal, runEndsAt: number): Promise<string> {
	// The post's budget ends early enough to leave 25 s for writing its result (two tries), however
	// late in the run it was claimed.
	const budget = Math.max(0, Math.min(POST_BUDGET_MS, runEndsAt - RESULT_RESERVE_MS - Date.now()));
	const postSignal = AbortSignal.timeout(budget);
	const platformFetch = bounded(30_000, postSignal, run);
	// Reading the media is part of the post's work, so it stops with the post too.
	const media: Supa = { ...db, fetch: bounded(DB_TIMEOUT_MS, postSignal, run) };
	const finish = (ok: boolean, extra: { id?: string; link?: string | null; error?: string }) =>
		rpc<boolean>(db, 'promote_finish_post', {
			p_id: post.id,
			p_claim: post.claim_token,
			p_ok: ok,
			p_platform_post_id: extra.id ?? null,
			p_permalink: extra.link ?? null,
			p_error: extra.error ?? null
		});
	if (!MEDIA_PATH.test(post.media_path) || !post.media_path.startsWith(`${post.org_id}/`)) {
		await finish(false, { error: 'the media is not in the label’s folder' });
		return 'bad media';
	}
	if (post.pending_since && Date.now() - Date.parse(post.pending_since) > GIVE_UP_MS) {
		// The platform has it but never confirmed: it may be up. Stop without retrying.
		const ended = await rpc<boolean>(db, 'promote_fail_post_final', {
			p_id: post.id,
			p_claim: post.claim_token,
			p_error:
				'the platform had not confirmed this post after 30 minutes; check the account before posting it again'
		});
		return ended ? 'gave up' : 'lost claim';
	}
	const [account] = await select<Account>(
		db,
		'promote_accounts',
		`id=eq.${post.account_id}&select=id,org_id,platform,external_id,handle`
	);
	if (!account) {
		await finish(false, { error: 'the account is gone' });
		return 'no account';
	}

	// Talking to the platform. Anything that fails here, before the platform has the post, is a
	// failed attempt; once it has a reference, onRef has recorded it and a later run checks on it.
	let result: Step;
	// Set once the platform has the post (a reference was recorded, now or by an earlier run).
	let handedOver: string | null = post.pending_ref;
	try {
		const cfg = appConfig(env);
		let stored = await token(db, account.id);
		const refreshed = await freshToken(account.platform, cfg, stored.token, platformFetch);
		if (refreshed.changed) {
			const saved = await rpc<boolean>(db, 'promote_update_token', {
				p_account: account.id,
				p_token: refreshed.token,
				p_expires_at: new Date(refreshed.token.expires_at * 1000).toISOString(),
				p_revision: stored.revision
			});
			// A reconnect landed while we refreshed: its token wins.
			stored = saved
				? { token: refreshed.token, revision: stored.revision + 1 }
				: await token(db, account.id);
		}
		result = await step(
			account.platform,
			cfg,
			account.external_id,
			stored.token,
			{
				kind: post.kind,
				caption: post.caption,
				mediaUrl: () => signedUrl(media, post.media_path),
				mediaSize: () => size(media, post.media_path),
				mediaRange: (start, end) => range(media, post.media_path, start, end),
				contentType: post.media_path.endsWith('.mov') ? 'video/quicktime' : 'video/mp4',
				pendingRef: post.pending_ref,
				handle: account.handle
			},
			{
				fetch: platformFetch,
				sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
				waitMs: 20_000,
				onRef: async (ref) => {
					const held = await withRetries(() =>
						rpc<boolean>(db, 'promote_mark_pending', {
							p_id: post.id,
							p_claim: post.claim_token,
							p_ref: ref
						})
					);
					if (!held) throw new Error('another run took over this post');
					handedOver = ref;
				},
				beforePublish: async (ref) => {
					// Recorded before the call goes out, so no later run sends it again.
					const held = await rpc<boolean>(db, 'promote_mark_pending', {
						p_id: post.id,
						p_claim: post.claim_token,
						p_ref: ref
					});
					if (!held) throw new Error('another run took over this post');
					handedOver = ref;
				}
			}
		);
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		if (error instanceof PromoteError && error.reconnect) {
			await rpc(db, 'promote_disconnect_account', {
				p_account: account.id,
				p_reason: `${message}; connect the account again`
			});
			return 'disconnected';
		}
		if (handedOver) {
			// The outcome is unknown (a timeout, a lost answer): keep the reference and check it on
			// the next run rather than posting again. A lost claim writes nothing.
			const held = await rpc<boolean>(db, 'promote_mark_pending', {
				p_id: post.id,
				p_claim: post.claim_token,
				p_ref: handedOver
			});
			return held ? 'unknown, checking again' : 'lost claim';
		}
		await finish(false, { error: message });
		return 'failed';
	}

	// Recording the result. A failure here is not a failed post: the post stays in publishing with
	// its reference, and the next run finds it published (or still processing) at the platform.
	if (result.state === 'published') {
		await withRetries(() =>
			finish(true, { id: result.postId ?? undefined, link: result.permalink })
		);
	} else if (result.state === 'pending') {
		await withRetries(() =>
			rpc(db, 'promote_mark_pending', {
				p_id: post.id,
				p_claim: post.claim_token,
				p_ref: result.ref
			})
		);
	} else {
		await withRetries(() => finish(false, { error: result.error }));
	}
	return result.state;
}

Deno.serve(async (request) => {
	const given = request.headers.get('x-promote-secret') ?? '';
	if (request.method !== 'POST' || !sameSecret(given, must(env, 'PROMOTE_CRON_SECRET'))) {
		return new Response('not found', { status: 404 });
	}
	const started = Date.now();
	const run = AbortSignal.timeout(RUN_DEADLINE_MS);
	const db: Supa = {
		url: must(env, 'SUPABASE_URL'),
		key: serviceKey(env),
		fetch: bounded(DB_TIMEOUT_MS, run)
	};
	const results: Record<string, string> = {};
	while (Date.now() - started < CLAIM_WINDOW_MS) {
		const [post] = await rpc<Post[]>(db, 'promote_claim_next', {});
		if (!post) break;
		try {
			results[post.id] = await work(db, post, run, started + RUN_DEADLINE_MS);
		} catch (error) {
			// The post stays in publishing; it is claimed again later (and failed after three tries).
			console.error('promote-publish', post.id, error);
			results[post.id] = 'error';
		}
	}
	let purged = 0;
	try {
		if (Date.now() - started > RUN_DEADLINE_MS - 20_000) throw new Error('no time left this run');
		for (const folder of await rpc<string[]>(db, 'promote_orphan_folders', {})) {
			purged += await removeFolder(db, folder);
		}
	} catch (error) {
		console.error('promote-publish: media cleanup', error);
	}
	return new Response(JSON.stringify({ worked: results, purged_files: purged }), {
		headers: { 'Content-Type': 'application/json' }
	});
});
