<script lang="ts">
	// Promote: posts made from the catalogue, approved by a person, then published to the label's
	// own Instagram and TikTok by LabelKit's server at the time set (knowledge labelkit 0070).
	import { ask, open } from '@tauri-apps/plugin-dialog';
	import { onDestroy, onMount } from 'svelte';
	import Campaign from './Campaign.svelte';
	import {
		api,
		euDateTime,
		localToIso,
		promote,
		type LabelRef,
		type Platform,
		type PostKind,
		type PromoteAccount,
		type PromotePost,
		type ReleaseSummary
	} from './api';

	type Props = { onerror: (m: string) => void; onok: (m: string) => void };
	let { onerror, onok }: Props = $props();

	const PLATFORMS: { id: Platform; name: string }[] = [
		{ id: 'instagram', name: 'Instagram' },
		{ id: 'tiktok', name: 'TikTok' }
	];
	const STATUS: Record<string, string> = {
		draft: 'Draft',
		approved: 'Approved',
		publishing: 'Posting…',
		published: 'Posted',
		failed: 'Failed',
		canceled: 'Canceled'
	};

	let labels = $state<LabelRef[] | null>(null);
	let orgId = $state('');
	let accounts = $state<PromoteAccount[]>([]);
	let posts = $state<PromotePost[]>([]);
	let releases = $state<ReleaseSummary[]>([]);
	let loading = $state(false);

	const label = $derived(labels?.find((l) => l.org_id === orgId));
	const canWrite = $derived(label?.role === 'owner' || label?.role === 'catalog_manager');
	const isOwner = $derived(label?.role === 'owner');
	const accountFor = (id: string) => accounts.find((a) => a.id === id);
	const platformName = (p: Platform) => PLATFORMS.find((x) => x.id === p)?.name ?? p;

	let seq = 0;
	async function load() {
		if (!orgId) return;
		const mine = ++seq;
		loading = true;
		try {
			const s = await promote.state(orgId);
			if (mine !== seq) return;
			accounts = s.accounts;
			posts = s.posts;
		} catch (e) {
			if (mine === seq) onerror(String(e));
		} finally {
			if (mine === seq) loading = false;
		}
	}

	let timer: ReturnType<typeof setInterval> | undefined;
	let fastUntil = 0;
	onMount(async () => {
		try {
			labels = await promote.labels();
			const writable = labels.find((l) => l.role === 'owner' || l.role === 'catalog_manager');
			orgId = (writable ?? labels[0])?.org_id ?? '';
			await load();
		} catch (e) {
			labels = [];
			onerror(String(e));
		}
		try {
			releases = await api.listReleases('');
		} catch {
			// The release picker is optional.
		}
		// Every 30 s, and every 5 s for two minutes after connecting an account.
		let tick = 0;
		timer = setInterval(() => {
			tick++;
			if (Date.now() < fastUntil || tick % 6 === 0) load();
		}, 5000);
	});
	onDestroy(() => clearInterval(timer));

	async function connect(platform: Platform) {
		try {
			await promote.connect(orgId, platform);
			fastUntil = Date.now() + 120_000;
			onok(`Finish signing in to ${platformName(platform)} in your browser.`);
		} catch (e) {
			onerror(String(e));
		}
	}

	// ---- composing
	type Draft = {
		id: string | null;
		account_id: string;
		caption: string;
		date: string;
		time: string;
		release_ref: string;
		media_path: string;
		file: string | null;
		kind: PostKind | null;
	};
	let draft = $state<Draft | null>(null);
	let saving = $state(false);

	const pad = (n: number) => String(n).padStart(2, '0');
	function tomorrowEvening(): { date: string; time: string } {
		const d = new Date(Date.now() + 86_400_000);
		return {
			date: `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`,
			time: '18:00'
		};
	}

	function newPost() {
		const first = accounts.find((a) => a.connected);
		draft = {
			id: null,
			account_id: first?.id ?? '',
			caption: '',
			...tomorrowEvening(),
			release_ref: '',
			media_path: '',
			file: null,
			kind: null
		};
	}

	function edit(p: PromotePost) {
		const d = new Date(p.scheduled_at);
		draft = {
			id: p.id,
			account_id: p.account_id,
			caption: p.caption,
			date: `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`,
			time: `${pad(d.getHours())}:${pad(d.getMinutes())}`,
			release_ref: p.release_ref ?? '',
			media_path: p.media_path,
			file: null,
			kind: p.kind
		};
	}

	function kindFor(platform: Platform | undefined, path: string): PostKind | null {
		const ext = path.split('.').pop()?.toLowerCase() ?? '';
		const video = ext === 'mp4' || ext === 'mov';
		const image = ext === 'jpg' || ext === 'jpeg';
		if (platform === 'instagram') return video ? 'reel' : image ? 'image' : null;
		if (platform === 'tiktok') return video ? 'video' : null;
		return null;
	}

	const draftAccount = $derived(draft ? accountFor(draft.account_id) : undefined);
	const draftKind = $derived(
		draft
			? draft.file
				? kindFor(draftAccount?.platform, draft.file)
				: kindFor(draftAccount?.platform, draft.media_path)
			: null
	);
	const captionLeft = $derived(draft ? 2200 - [...draft.caption].length : 2200);

	async function pickFile() {
		if (!draft) return;
		const picked = await open({
			multiple: false,
			filters: [{ name: 'Images and videos', extensions: ['jpg', 'jpeg', 'mp4', 'mov'] }]
		});
		if (typeof picked === 'string') draft.file = picked;
	}

	async function saveDraft() {
		if (!draft || saving) return;
		const when = localToIso(draft.date, draft.time);
		if (!draft.account_id) return onerror('Pick an account to post to.');
		if (!draft.file && !draft.media_path) return onerror('Pick an image or a video.');
		if (!draftKind) {
			return onerror(
				draftAccount?.platform === 'tiktok'
					? 'TikTok takes MP4 or MOV videos.'
					: 'Instagram takes JPEG images and MP4 or MOV videos.'
			);
		}
		if (!when) return onerror('Pick a date and time for the post.');
		if (captionLeft < 0) return onerror('Captions can be up to 2,200 characters.');
		saving = true;
		try {
			const media = draft.file ? await promote.upload(orgId, draft.file) : draft.media_path;
			await promote.save({
				id: draft.id,
				org_id: orgId,
				account_id: draft.account_id,
				kind: draftKind,
				caption: draft.caption,
				media_path: media,
				scheduled_at: when,
				release_ref: draft.release_ref || null
			});
			onok(draft.id ? 'Saved. It needs approving again before it posts.' : 'Draft saved.');
			draft = null;
		} catch (e) {
			onerror(String(e));
		} finally {
			saving = false;
			await load();
		}
	}

	async function approve(p: PromotePost) {
		const { id, updated_at } = p;
		const reviewedOrg = orgId;
		const account = accountFor(p.account_id);
		const where = account
			? `${platformName(account.platform)} (@${account.handle})`
			: 'the account';
		const ok = await ask(
			`Post this ${p.kind} to ${where} on ${euDateTime(p.scheduled_at)}?\n\n${p.caption}`,
			{
				title: 'Approve this post',
				kind: 'info',
				okLabel: 'Approve',
				cancelLabel: 'Not yet'
			}
		);
		if (!ok || orgId !== reviewedOrg) return;
		try {
			await promote.approve(id, updated_at);
			onok(`Approved. It posts on ${euDateTime(p.scheduled_at)}.`);
		} catch (e) {
			onerror(String(e));
		}
		await load();
	}

	async function cancel(p: PromotePost) {
		const ok = await ask('Cancel this post? It will not be posted.', {
			title: 'Cancel post',
			kind: 'warning',
			okLabel: 'Cancel post',
			cancelLabel: 'Keep it'
		});
		if (!ok) return;
		try {
			await promote.cancel(p.id);
			onok('Canceled.');
		} catch (e) {
			onerror(String(e));
		}
		await load();
	}

	async function copy(text: string) {
		try {
			await navigator.clipboard.writeText(text);
			onok('Link copied.');
		} catch {
			onerror("Couldn't copy the link.");
		}
	}

	const releaseName = (upc: string | null) => {
		if (!upc) return '';
		const r = releases.find((x) => x.upc === upc);
		return r ? `${r.title}${r.display_artist_name ? ` — ${r.display_artist_name}` : ''}` : upc;
	};
	const editable = (p: PromotePost) =>
		['draft', 'approved', 'failed'].includes(p.status) && !(p.status === 'failed' && p.pending_ref);
	const cancelable = (p: PromotePost) => ['draft', 'approved', 'failed'].includes(p.status);
</script>

<div class="promote">
	{#if labels === null}
		<p class="muted">Loading…</p>
	{:else if labels.length === 0}
		<section class="panel">
			<h2>Promote</h2>
			<p>
				Promote posts to your label's Instagram and TikTok. Your account isn't in a label on
				LabelKit's server yet; ask LabelKit to set one up for you.
			</p>
		</section>
	{:else}
		<header class="head">
			<h2>Promote</h2>
			{#if labels.length > 1}
				<select
					value={orgId}
					disabled={saving}
					onchange={(e) => {
						orgId = e.currentTarget.value;
						draft = null;
						accounts = [];
						posts = [];
						void load();
					}}
					aria-label="Label"
				>
					{#each labels as l (l.org_id)}<option value={l.org_id}>{l.name}</option>{/each}
				</select>
			{:else}
				<span class="muted">{label?.name}</span>
			{/if}
			<span class="spacer"></span>
			{#if loading}<span class="muted small">Updating…</span>{/if}
			<button class="btn" type="button" onclick={load}>Refresh</button>
			{#if canWrite}
				<button
					class="btn primary"
					type="button"
					onclick={newPost}
					disabled={!accounts.some((a) => a.connected)}
					title={accounts.some((a) => a.connected) ? '' : 'Connect an account first'}
				>
					New post
				</button>
			{/if}
		</header>

		<section class="accounts" aria-label="Accounts">
			{#each PLATFORMS as p (p.id)}
				{@const linked = accounts.filter((a) => a.platform === p.id)}
				<div class="panel account">
					<strong>{p.name}</strong>
					{#each linked as a (a.id)}
						<span class:bad={!a.connected}>
							@{a.handle}{#if !a.connected}
								— disconnected{/if}
						</span>
					{/each}
					{#if linked.length === 0}<span class="muted">Not connected</span>{/if}
					{#if isOwner}
						<button class="btn small" type="button" onclick={() => connect(p.id)}>
							{linked.some((a) => !a.connected)
								? 'Reconnect'
								: linked.length
									? 'Connect another'
									: 'Connect'}
						</button>
					{/if}
					{#if p.id === 'tiktok'}
						<span class="muted small">Private posts only until TikTok approves LabelKit.</span>
					{/if}
				</div>
			{/each}
		</section>

		{#if label && canWrite && labels.filter((l) => l.name === label.name).length === 1}
			{#key orgId}
				<Campaign {label} {releases} {accounts} refresh={load} />
			{/key}
		{/if}

		{#if posts.length === 0}
			<p class="muted">No posts yet.</p>
		{:else}
			<table class="posts">
				<thead>
					<tr>
						<th>When</th>
						<th>Where</th>
						<th>Post</th>
						<th>Status</th>
						<th></th>
					</tr>
				</thead>
				<tbody>
					{#each posts as p (p.id)}
						{@const a = accountFor(p.account_id)}
						<tr>
							<td class="nowrap">{euDateTime(p.published_at ?? p.scheduled_at)}</td>
							<td class="nowrap">{a ? `${platformName(a.platform)} @${a.handle}` : '—'}</td>
							<td>
								<span class="kind">{p.kind}</span>
								{p.caption.split('\n')[0] || '(no caption)'}
								{#if p.release_ref}<div class="muted small">{releaseName(p.release_ref)}</div>{/if}
							</td>
							<td>
								<span class="status {p.status}">{STATUS[p.status] ?? p.status}</span>
								{#if p.last_error}<div class="error small">{p.last_error}</div>{/if}
							</td>
							<td>
								<div class="actions">
									{#if p.permalink}
										<button class="btn small" type="button" onclick={() => copy(p.permalink!)}>
											Copy link
										</button>
									{/if}
									{#if canWrite && p.status === 'draft'}
										<button class="btn small primary" type="button" onclick={() => approve(p)}>
											Approve
										</button>
									{/if}
									{#if canWrite && editable(p)}
										<button class="btn small" type="button" onclick={() => edit(p)}>Edit</button>
									{/if}
									{#if canWrite && cancelable(p)}
										<button class="btn small" type="button" onclick={() => cancel(p)}>
											Cancel
										</button>
									{/if}
								</div>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{/if}
	{/if}
</div>

{#if draft}
	<div
		class="scrim"
		role="presentation"
		onclick={(e) => e.target === e.currentTarget && (draft = null)}
	>
		<div
			class="dialog"
			role="dialog"
			aria-modal="true"
			aria-label={draft.id ? 'Edit post' : 'New post'}
		>
			<h2>{draft.id ? 'Edit post' : 'New post'}</h2>
			<label>
				Account
				<select bind:value={draft.account_id}>
					{#each accounts.filter((a) => a.connected) as a (a.id)}
						<option value={a.id}>{platformName(a.platform)} @{a.handle}</option>
					{/each}
				</select>
			</label>
			<div class="file">
				<button class="btn" type="button" onclick={pickFile}>Choose image or video…</button>
				<span class="muted">
					{draft.file
						? draft.file.split('/').pop()
						: draft.media_path
							? 'Current file'
							: 'Nothing chosen'}
					{#if draftKind}· {draftKind}{/if}
				</span>
			</div>
			<label>
				Caption <span class="muted small" class:error={captionLeft < 0}>{captionLeft} left</span>
				<textarea rows="5" bind:value={draft.caption}></textarea>
			</label>
			<div class="grid2">
				<label>Date <input type="date" bind:value={draft.date} /></label>
				<label>Time <input type="time" step="60" bind:value={draft.time} /></label>
			</div>
			<label>
				Release (optional)
				<select bind:value={draft.release_ref}>
					<option value="">None</option>
					{#each releases as r (r.id)}
						<option value={r.upc}>
							{r.title}{r.display_artist_name ? ` — ${r.display_artist_name}` : ''}
						</option>
					{/each}
				</select>
			</label>
			<p class="muted small">
				A post is only posted after someone approves it. Editing an approved post makes it a draft
				again.
			</p>
			<div class="buttons">
				<button class="btn" type="button" onclick={() => (draft = null)}>Close</button>
				<button class="btn primary" type="button" onclick={saveDraft} disabled={saving}>
					{saving ? 'Saving…' : 'Save draft'}
				</button>
			</div>
		</div>
	</div>
{/if}

<style>
	.promote {
		display: grid;
		gap: var(--space-4);
		padding: var(--space-4);
		align-content: start;
		overflow: auto;
	}
	.head {
		display: flex;
		align-items: center;
		gap: var(--space-3);
	}
	.head h2 {
		margin: 0;
	}
	.spacer {
		flex: 1;
	}
	.accounts {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: var(--space-3);
	}
	.account {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2) var(--space-3);
	}
	.panel {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		padding: var(--space-4);
		box-shadow: var(--shadow);
	}
	.posts {
		width: 100%;
		border-collapse: collapse;
	}
	.posts th,
	.posts td {
		text-align: left;
		padding: var(--space-2);
		border-bottom: var(--border-width) solid var(--line);
		vertical-align: top;
	}
	.nowrap {
		white-space: nowrap;
	}
	.actions {
		display: flex;
		gap: var(--space-1);
		justify-content: flex-end;
		flex-wrap: wrap;
	}
	.kind {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		margin-right: var(--space-1);
	}
	.status.published {
		font-weight: var(--weight-heading);
	}
	.status.failed,
	.bad,
	.error {
		color: var(--danger);
	}
	.muted {
		opacity: 0.7;
	}
	.small {
		font-size: var(--step--1);
	}
	.file {
		display: flex;
		align-items: center;
		gap: var(--space-3);
	}
	label {
		display: grid;
		gap: var(--space-1);
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
	}
	.grid2 {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: var(--space-3);
	}
	.scrim {
		position: fixed;
		inset: 0;
		background: rgb(0 0 0 / 0.35);
		display: grid;
		place-items: center;
		padding: var(--space-5);
	}
	.dialog {
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		box-shadow: var(--elev-pop);
		padding: var(--space-5);
		width: min(640px, 100%);
		max-height: 88vh;
		overflow: auto;
		display: grid;
		gap: var(--space-3);
	}
	.dialog h2 {
		margin: 0;
	}
	.buttons {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-2);
	}
</style>
