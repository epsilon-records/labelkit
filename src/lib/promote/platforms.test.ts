import { describe, expect, it } from 'vitest';
import {
	authorizeUrl,
	freshToken,
	PromoteError,
	signState,
	step,
	tiktokChunks,
	verifyState,
	type AppConfig,
	type Fetch,
	type PostInput,
	type StoredToken
} from '../../../supabase/functions/_shared/promote';

const cfg: AppConfig = {
	instagramClientId: 'ig-id',
	instagramClientSecret: 'ig-secret',
	tiktokClientKey: 'tt-key',
	tiktokClientSecret: 'tt-secret',
	redirectUri: 'https://x.supabase.co/functions/v1/promote-connect/callback',
	tiktokAudited: false
};

type Call = { url: string; method: string; body?: unknown; headers?: Record<string, string> };

/** A platform that answers from a script, in order, and records what it was asked. */
function platform(answers: Array<[number, unknown]>) {
	const calls: Call[] = [];
	const fetch: Fetch = async (url, init) => {
		calls.push({
			url,
			method: init?.method ?? 'GET',
			body: init?.body,
			headers: init?.headers as Record<string, string> | undefined
		});
		const next = answers.shift();
		if (!next) throw new Error(`unexpected call to ${url}`);
		return new Response(JSON.stringify(next[1]), { status: next[0] });
	};
	return { fetch, calls };
}

const MB = 1024 * 1024;
const token: StoredToken = {
	access_token: 'tok',
	expires_at: 2_000_000_000,
	issued_at: 1_000_000_000
};
const MEDIA_URL = 'https://x.supabase.co/storage/v1/object/sign/promote-media/a.mp4?token=t';
const post = (over: Partial<PostInput> = {}): PostInput => ({
	kind: 'reel',
	caption: 'Out now',
	mediaUrl: async () => MEDIA_URL,
	mediaSize: async () => 1000,
	mediaRange: async (start, end) => new Uint8Array(end - start + 1),
	contentType: 'video/mp4',
	pendingRef: null,
	handle: 'epsilon',
	...over
});
let refs: string[] = [];
const opts = (fetch: Fetch, waitMs = 0) => {
	refs = [];
	return {
		fetch,
		sleep: async () => {},
		waitMs,
		onRef: async (ref: string) => {
			refs.push(ref);
		},
		beforePublish: async (ref: string) => {
			refs.push(ref);
		}
	};
};

describe('sign-in links', () => {
	it('asks Instagram for basic access and publishing only', () => {
		const url = new URL(authorizeUrl('instagram', cfg, 'S'));
		expect(url.origin + url.pathname).toBe('https://www.instagram.com/oauth/authorize');
		expect(url.searchParams.get('scope')).toBe(
			'instagram_business_basic,instagram_business_content_publish'
		);
		expect(url.searchParams.get('redirect_uri')).toBe(cfg.redirectUri);
		expect(url.searchParams.get('state')).toBe('S');
	});

	it('asks TikTok for basic info and video publishing only', () => {
		const url = new URL(authorizeUrl('tiktok', cfg, 'S'));
		expect(url.searchParams.get('client_key')).toBe('tt-key');
		expect(url.searchParams.get('scope')).toBe('user.info.basic,user.info.profile,video.publish');
	});

	it('refuses to build a link when the app is not configured', () => {
		expect(() => authorizeUrl('instagram', { ...cfg, instagramClientId: undefined }, 'S')).toThrow(
			PromoteError
		);
	});
});

describe('signed state', () => {
	const secret = 'x'.repeat(40);
	const state = {
		org: 'o',
		user: 'u',
		platform: 'tiktok' as const,
		exp: 2_000_000_000,
		nonce: 'n'
	};

	it('round-trips', async () => {
		expect(await verifyState(await signState(state, secret), secret, 1_900_000_000)).toEqual(state);
	});

	it('rejects a tampered state', async () => {
		const signed = await signState(state, secret);
		const forged = await signState({ ...state, org: 'other' }, 'y'.repeat(40));
		await expect(
			verifyState(`${forged.split('.')[0]}.${signed.split('.')[1]}`, secret)
		).rejects.toThrow('not valid');
	});

	it('rejects an expired state', async () => {
		await expect(
			verifyState(await signState(state, secret), secret, 2_000_000_001)
		).rejects.toThrow('expired');
	});

	it('refuses a short secret', async () => {
		await expect(signState(state, 'short')).rejects.toThrow('32');
	});
});

describe('TikTok chunks', () => {
	it('sends small files whole', () => {
		expect(tiktokChunks(3 * MB)).toEqual({
			chunkSize: 3 * MB,
			count: 1,
			ranges: [[0, 3 * MB - 1]]
		});
		expect(tiktokChunks(64 * MB).count).toBe(1);
	});

	it('cuts large files into 32 MB chunks and folds the rest into the last', () => {
		const size = 100 * MB + 5;
		const plan = tiktokChunks(size);
		expect(plan.chunkSize).toBe(32 * MB);
		expect(plan.count).toBe(3);
		expect(plan.ranges[2]).toEqual([64 * MB, size - 1]);
		const covered = plan.ranges.reduce((n, [a, b]) => n + (b - a + 1), 0);
		expect(covered).toBe(size);
		expect(size - 1 - 64 * MB + 1).toBeLessThanOrEqual(128 * MB);
	});

	it('refuses an empty file', () => {
		expect(() => tiktokChunks(0)).toThrow(PromoteError);
	});
});

describe('token refresh', () => {
	const day = 86400;

	it('leaves a fresh Instagram token alone', async () => {
		const { fetch, calls } = platform([]);
		const at = 1_500_000_000;
		const result = await freshToken(
			'instagram',
			cfg,
			{ access_token: 'a', expires_at: at + 30 * day, issued_at: at - 2 * day },
			fetch,
			at
		);
		expect(result.changed).toBe(false);
		expect(calls).toHaveLength(0);
	});

	it('refreshes an Instagram token in its last week', async () => {
		const { fetch, calls } = platform([[200, { access_token: 'b', expires_in: 60 * day }]]);
		const at = 1_500_000_000;
		const result = await freshToken(
			'instagram',
			cfg,
			{ access_token: 'a', expires_at: at + 3 * day, issued_at: at - 57 * day },
			fetch,
			at
		);
		expect(result).toEqual({
			token: { access_token: 'b', expires_at: at + 60 * day, issued_at: at },
			changed: true
		});
		expect(calls[0].url).toContain('grant_type=ig_refresh_token');
	});

	it('asks for a reconnect when an Instagram token has expired', async () => {
		const { fetch } = platform([]);
		await expect(
			freshToken('instagram', cfg, { ...token, expires_at: 10 }, fetch, 20)
		).rejects.toMatchObject({ reconnect: true });
	});

	it('refreshes a TikTok token about to expire', async () => {
		const { fetch, calls } = platform([
			[
				200,
				{
					access_token: 'n',
					expires_in: day,
					refresh_token: 'r2',
					refresh_expires_in: 365 * day,
					open_id: 'o'
				}
			]
		]);
		const result = await freshToken(
			'tiktok',
			cfg,
			{
				access_token: 'o',
				expires_at: 1000,
				refresh_token: 'r',
				refresh_expires_at: 10_000_000_000,
				issued_at: 0
			},
			fetch,
			900
		);
		expect(result.changed).toBe(true);
		expect(result.token.refresh_token).toBe('r2');
		expect(String(calls[0].body)).toContain('grant_type=refresh_token');
	});

	it('asks for a reconnect when TikTok refuses the refresh', async () => {
		const { fetch } = platform([
			[400, { error: 'invalid_grant', error_description: 'Refresh token is invalid' }]
		]);
		await expect(
			freshToken(
				'tiktok',
				cfg,
				{
					access_token: 'o',
					expires_at: 0,
					refresh_token: 'r',
					refresh_expires_at: 10_000_000_000,
					issued_at: 0
				},
				fetch,
				1
			)
		).rejects.toMatchObject({ reconnect: true });
	});
});

describe('Instagram publishing', () => {
	it('creates a reel container, publishes it when finished, and finds the link', async () => {
		const { fetch, calls } = platform([
			[200, { id: 'c1' }],
			[200, { status_code: 'FINISHED' }],
			[200, { id: 'm1' }],
			[200, { permalink: 'https://www.instagram.com/reel/abc/' }]
		]);
		const result = await step('instagram', cfg, '1784', token, post(), opts(fetch));
		expect(result).toEqual({
			state: 'published',
			postId: 'm1',
			permalink: 'https://www.instagram.com/reel/abc/'
		});
		const created = new URLSearchParams(String(calls[0].body));
		expect(calls[0].url).toBe('https://graph.instagram.com/v25.0/1784/media');
		expect(created.get('media_type')).toBe('REELS');
		expect(created.get('video_url')).toBe(MEDIA_URL);
		expect(created.get('caption')).toBe('Out now');
		expect(new URLSearchParams(String(calls[2].body)).get('creation_id')).toBe('c1');
		// The container is recorded when made, and again as sent just before the publish call.
		expect(refs).toEqual(['c1', 'sent:c1']);
	});

	it('sends an image as image_url without a media type', async () => {
		const { fetch, calls } = platform([
			[200, { id: 'c1' }],
			[200, { status_code: 'FINISHED' }],
			[200, { id: 'm1' }],
			[200, {}]
		]);
		await step(
			'instagram',
			cfg,
			'1784',
			token,
			post({ kind: 'image', mediaUrl: async () => 'https://x/a.jpg' }),
			opts(fetch)
		);
		const created = new URLSearchParams(String(calls[0].body));
		expect(created.get('image_url')).toBe('https://x/a.jpg');
		expect(created.has('media_type')).toBe(false);
	});

	it('leaves a container that is still processing for the next run', async () => {
		const { fetch } = platform([
			[200, { id: 'c1' }],
			[200, { status_code: 'IN_PROGRESS' }]
		]);
		expect(await step('instagram', cfg, '1784', token, post(), opts(fetch))).toEqual({
			state: 'pending',
			ref: 'c1'
		});
	});

	it('checks on a pending container without creating another', async () => {
		const { fetch, calls } = platform([
			[200, { status_code: 'FINISHED' }],
			[200, { id: 'm1' }],
			[200, {}]
		]);
		await step('instagram', cfg, '1784', token, post({ pendingRef: 'c1' }), opts(fetch));
		expect(calls.some((c) => c.url.endsWith('/media'))).toBe(false);
	});

	it('treats a container an earlier run already published as published, not failed', async () => {
		const { fetch, calls } = platform([[200, { status_code: 'PUBLISHED' }]]);
		const result = await step(
			'instagram',
			cfg,
			'1784',
			token,
			post({ pendingRef: 'c1' }),
			opts(fetch)
		);
		expect(result).toEqual({ state: 'published', postId: null, permalink: null });
		expect(calls.some((c) => c.url.endsWith('/media_publish'))).toBe(false);
	});

	it('stops creating if the run lost its claim on the post', async () => {
		const { fetch } = platform([[200, { id: 'c1' }]]);
		const lost = {
			...opts(fetch),
			onRef: async () => {
				throw new Error('another run took over this post');
			}
		};
		await expect(step('instagram', cfg, '1784', token, post(), lost)).rejects.toThrow('took over');
	});

	it('does not publish once the run has lost its claim', async () => {
		const { fetch, calls } = platform([[200, { status_code: 'FINISHED' }]]);
		const lost = {
			...opts(fetch),
			beforePublish: async () => {
				throw new Error('another run took over this post');
			}
		};
		await expect(
			step('instagram', cfg, '1784', token, post({ pendingRef: 'c1' }), lost)
		).rejects.toThrow('took over');
		expect(calls.some((c) => c.url.endsWith('/media_publish'))).toBe(false);
	});

	it('never sends the publish call twice for a container already sent', async () => {
		const { fetch, calls } = platform([[200, { status_code: 'FINISHED' }]]);
		const result = await step(
			'instagram',
			cfg,
			'1784',
			token,
			post({ pendingRef: 'sent:c1' }),
			opts(fetch)
		);
		expect(result).toEqual({ state: 'pending', ref: 'sent:c1' });
		expect(calls[0].url).toContain('/c1?');
		expect(calls.some((c) => c.url.endsWith('/media_publish'))).toBe(false);
	});

	it('finds a sent container published', async () => {
		const { fetch } = platform([[200, { status_code: 'PUBLISHED' }]]);
		expect(
			await step('instagram', cfg, '1784', token, post({ pendingRef: 'sent:c1' }), opts(fetch))
		).toEqual({
			state: 'published',
			postId: null,
			permalink: null
		});
	});

	it('makes no check when there is no budget left', async () => {
		const { fetch, calls } = platform([]);
		const late = {
			...opts(fetch, 1000),
			now: (() => {
				let t = 0;
				return () => (t += 2000);
			})()
		};
		expect(await step('instagram', cfg, '1784', token, post({ pendingRef: 'c1' }), late)).toEqual({
			state: 'pending',
			ref: 'c1'
		});
		expect(calls).toHaveLength(0);
	});

	it('never starts a status check after the budget is spent', async () => {
		let clock = 0;
		const { fetch, calls } = platform([
			[200, { status_code: 'IN_PROGRESS' }],
			[200, { status_code: 'IN_PROGRESS' }]
		]);
		const timed = {
			...opts(fetch, 8000),
			now: () => clock,
			sleep: async (ms: number) => {
				clock += ms;
			}
		};
		const result = await step('instagram', cfg, '1784', token, post({ pendingRef: 'c1' }), timed);
		expect(result).toEqual({ state: 'pending', ref: 'c1' });
		// One check at 0 s, a 5 s wait, one at 5 s, a 3 s wait to the end of the budget: two checks.
		expect(calls).toHaveLength(2);
		expect(clock).toBe(8000);
	});

	it('fails when Instagram cannot process the media', async () => {
		const { fetch } = platform([
			[200, { id: 'c1' }],
			[200, { status_code: 'ERROR', status: 'Error: unsupported format' }]
		]);
		const result = await step('instagram', cfg, '1784', token, post(), opts(fetch));
		expect(result).toMatchObject({ state: 'failed' });
	});

	it('marks a revoked token as needing a reconnect', async () => {
		const { fetch } = platform([
			[400, { error: { message: 'Error validating access token', code: 190 } }]
		]);
		await expect(step('instagram', cfg, '1784', token, post(), opts(fetch))).rejects.toMatchObject({
			reconnect: true
		});
	});

	it('refuses a video kind', async () => {
		const { fetch } = platform([]);
		expect(
			await step('instagram', cfg, '1784', token, post({ kind: 'video' }), opts(fetch))
		).toMatchObject({ state: 'failed' });
	});
});

describe('TikTok publishing', () => {
	const ok = { error: { code: 'ok', message: '' } };

	it('posts privately until the app is audited, uploading the file in one chunk', async () => {
		const { fetch, calls } = platform([
			[200, { data: { privacy_level_options: ['PUBLIC_TO_EVERYONE', 'SELF_ONLY'] }, ...ok }],
			[200, { data: { publish_id: 'p1', upload_url: 'https://upload.tiktok/x' }, ...ok }],
			[201, {}],
			[200, { data: { status: 'PROCESSING_UPLOAD' }, ...ok }]
		]);
		const result = await step('tiktok', cfg, 'o', token, post({ kind: 'video' }), opts(fetch));
		expect(result).toEqual({ state: 'pending', ref: 'p1' });
		const init = JSON.parse(String(calls[1].body));
		expect(init.post_info).toEqual({ title: 'Out now', privacy_level: 'SELF_ONLY' });
		expect(init.source_info).toEqual({
			source: 'FILE_UPLOAD',
			video_size: 1000,
			chunk_size: 1000,
			total_chunk_count: 1
		});
		expect(calls[2].headers?.['Content-Range']).toBe('bytes 0-999/1000');
		expect(refs).toEqual(['p1']);
	});

	it('posts publicly once audited, and links the public post', async () => {
		const { fetch, calls } = platform([
			[200, { data: { privacy_level_options: ['PUBLIC_TO_EVERYONE', 'SELF_ONLY'] }, ...ok }],
			[200, { data: { publish_id: 'p1', upload_url: 'https://upload.tiktok/x' }, ...ok }],
			[201, {}],
			[200, { data: { status: 'PUBLISH_COMPLETE', publicaly_available_post_id: [7123] }, ...ok }]
		]);
		const result = await step(
			'tiktok',
			{ ...cfg, tiktokAudited: true },
			'o',
			token,
			post({ kind: 'video' }),
			opts(fetch)
		);
		expect(JSON.parse(String(calls[1].body)).post_info.privacy_level).toBe('PUBLIC_TO_EVERYONE');
		expect(result).toEqual({
			state: 'published',
			postId: '7123',
			permalink: 'https://www.tiktok.com/@epsilon/video/7123'
		});
	});

	it('treats a failed last part as unknown, an earlier one as a failure', async () => {
		const size = 100 * MB;
		const big = (status: number[]) => {
			const answers: Array<[number, unknown]> = [
				[200, { data: { privacy_level_options: ['SELF_ONLY'] }, ...ok }],
				[200, { data: { publish_id: 'p1', upload_url: 'https://upload.tiktok/x' }, ...ok }],
				...status.map((s) => [s, {}] as [number, unknown])
			];
			return platform(answers).fetch;
		};
		const video = post({ kind: 'video', mediaSize: async () => size });
		expect(await step('tiktok', cfg, 'o', token, video, opts(big([206, 206, 503])))).toEqual({
			state: 'pending',
			ref: 'p1'
		});
		expect(await step('tiktok', cfg, 'o', token, video, opts(big([503])))).toMatchObject({
			state: 'failed'
		});
	});

	it('uploads a large video chunk by chunk, reading each part on its own', async () => {
		const size = 100 * MB + 5;
		const reads: [number, number][] = [];
		const { fetch, calls } = platform([
			[200, { data: { privacy_level_options: ['SELF_ONLY'] }, ...ok }],
			[200, { data: { publish_id: 'p1', upload_url: 'https://upload.tiktok/x' }, ...ok }],
			[206, {}],
			[206, {}],
			[201, {}],
			[200, { data: { status: 'PROCESSING_UPLOAD' }, ...ok }]
		]);
		const big = post({
			kind: 'video',
			mediaSize: async () => size,
			mediaRange: async (start, end) => {
				reads.push([start, end]);
				return new Uint8Array(0);
			}
		});
		await step('tiktok', cfg, 'o', token, big, opts(fetch));
		expect(reads).toEqual([
			[0, 32 * MB - 1],
			[32 * MB, 64 * MB - 1],
			[64 * MB, size - 1]
		]);
		expect(calls[4].headers?.['Content-Range']).toBe(`bytes ${64 * MB}-${size - 1}/${size}`);
	});

	it('links a post only through a real username', async () => {
		const { fetch } = platform([
			[200, { data: { status: 'PUBLISH_COMPLETE', publicaly_available_post_id: [7] }, ...ok }]
		]);
		const result = await step(
			'tiktok',
			cfg,
			'o',
			token,
			post({ kind: 'video', pendingRef: 'p1', handle: 'Epsilon Records' }),
			opts(fetch)
		);
		expect(result).toEqual({ state: 'published', postId: '7', permalink: null });
	});

	it('reports TikTok’s reason when a post fails', async () => {
		const { fetch } = platform([
			[200, { data: { status: 'FAILED', fail_reason: 'duration_check_failed' }, ...ok }]
		]);
		expect(
			await step('tiktok', cfg, 'o', token, post({ kind: 'video', pendingRef: 'p1' }), opts(fetch))
		).toEqual({
			state: 'failed',
			error: 'TikTok: duration_check_failed'
		});
	});

	it('treats an error code in a 200 answer as a failure', async () => {
		const { fetch } = platform([
			[200, { data: {}, error: { code: 'spam_risk_too_many_posts', message: 'Too many posts' } }]
		]);
		await expect(
			step('tiktok', cfg, 'o', token, post({ kind: 'video' }), opts(fetch))
		).rejects.toThrow('Too many posts');
	});

	it('refuses images', async () => {
		const { fetch } = platform([]);
		expect(
			await step('tiktok', cfg, 'o', token, post({ kind: 'image' }), opts(fetch))
		).toMatchObject({ state: 'failed' });
	});
});
