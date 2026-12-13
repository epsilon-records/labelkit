/**
 * Promote: the publisher (knowledge labelkit 0070). A scheduled call every minute (see
 * docs/promote.md) runs it; it claims the posts that are due, or that a platform is still
 * processing, and does one step of work on each: start the post, check on it, publish it.
 *
 * Called with the x-promote-secret header (PROMOTE_CRON_SECRET), never by users. JWT checking is
 * off for this function in config.toml for that reason.
 */
import { appConfig, must, serviceKey } from '../_shared/config.ts';
import { download, rpc, select, signedUrl, type Supa } from '../_shared/db.ts';
import {
	freshToken,
	PromoteError,
	step,
	type Kind,
	type Platform,
	type StoredToken
} from '../_shared/promote.ts';

const env = { get: (name: string) => Deno.env.get(name) };
const GIVE_UP_MS = 30 * 60 * 1000;

interface Post {
	id: string;
	org_id: string;
	account_id: string;
	kind: Kind;
	caption: string;
	media_path: string;
	pending_ref: string | null;
	pending_since: string | null;
}

interface Account {
	id: string;
	org_id: string;
	platform: Platform;
	external_id: string;
	handle: string;
}

function sameSecret(a: string, b: string): boolean {
	if (a.length !== b.length) return false;
	let diff = 0;
	for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
	return diff === 0;
}

async function work(db: Supa, post: Post): Promise<string> {
	const finish = (ok: boolean, extra: { id?: string; link?: string | null; error?: string }) =>
		rpc(db, 'promote_finish_post', {
			p_id: post.id,
			p_ok: ok,
			p_platform_post_id: extra.id ?? null,
			p_permalink: extra.link ?? null,
			p_error: extra.error ?? null
		});
	if (post.pending_since && Date.now() - Date.parse(post.pending_since) > GIVE_UP_MS) {
		await finish(false, { error: 'the platform was still processing the media after 30 minutes' });
		return 'gave up';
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
	const cfg = appConfig(env);
	try {
		const stored = await rpc<StoredToken | null>(db, 'promote_account_token', {
			p_account: account.id
		});
		if (!stored) throw new PromoteError('the account has no token; connect it again', true);
		const { token, changed } = await freshToken(account.platform, cfg, stored, fetch);
		if (changed) {
			await rpc(db, 'promote_update_token', {
				p_account: account.id,
				p_token: token,
				p_expires_at: new Date(token.expires_at * 1000).toISOString()
			});
		}
		const result = await step(
			account.platform,
			cfg,
			account.external_id,
			token,
			{
				kind: post.kind,
				caption: post.caption,
				mediaUrl:
					account.platform === 'instagram' && !post.pending_ref
						? await signedUrl(db, post.media_path)
						: '',
				media: () => download(db, post.media_path),
				pendingRef: post.pending_ref,
				handle: account.handle
			},
			{ fetch, sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)), waitMs: 20_000 }
		);
		if (result.state === 'published')
			await finish(true, { id: result.postId, link: result.permalink });
		else if (result.state === 'pending')
			await rpc(db, 'promote_mark_pending', { p_id: post.id, p_ref: result.ref });
		else await finish(false, { error: result.error });
		return result.state;
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		if (error instanceof PromoteError && error.reconnect) {
			await rpc(db, 'promote_disconnect_account', {
				p_account: account.id,
				p_reason: `${message}; connect the account again`
			});
			return 'disconnected';
		}
		await finish(false, { error: message });
		return 'failed';
	}
}

Deno.serve(async (request) => {
	const given = request.headers.get('x-promote-secret') ?? '';
	if (request.method !== 'POST' || !sameSecret(given, must(env, 'PROMOTE_CRON_SECRET'))) {
		return new Response('not found', { status: 404 });
	}
	const db: Supa = { url: must(env, 'SUPABASE_URL'), key: serviceKey(env), fetch };
	const posts = await rpc<Post[]>(db, 'promote_claim_due', { p_limit: 5 });
	const results: Record<string, string> = {};
	for (const post of posts) {
		try {
			results[post.id] = await work(db, post);
		} catch (error) {
			// The post stays in publishing; claim_due picks it up again after 15 minutes.
			console.error('promote-publish', post.id, error);
			results[post.id] = 'error';
		}
	}
	return new Response(JSON.stringify({ claimed: posts.length, results }), {
		headers: { 'Content-Type': 'application/json' }
	});
});
