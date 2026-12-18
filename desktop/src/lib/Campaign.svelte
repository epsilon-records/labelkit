<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	import { onDestroy } from 'svelte';
	import {
		api,
		localToIso,
		promote,
		type Asset,
		type LabelRef,
		type PromoteAccount,
		type ReleaseDetail,
		type ReleaseSummary
	} from './api';
	import { highlight, localPeaks, propose, waveform, type Proposal } from './campaign';
	import { jpeg, poster, video } from './campaignMedia';

	let {
		label,
		releases,
		accounts,
		refresh
	}: {
		label: LabelRef;
		releases: ReleaseSummary[];
		accounts: PromoteAccount[];
		refresh: () => Promise<void>;
	} = $props();
	let release = $state('');
	let detail = $state<ReleaseDetail>();
	let master = $state('');
	let length = $state(20);
	let voice = $state('');
	let link = $state('');
	let analysis = $state<FileList>();
	let accountId = $state('');
	const account = $derived(accounts.find((a) => a.id === accountId && a.connected));
	let busy = $state('');
	let error = $state('');
	let proposals = $state<Proposal[]>([]);
	let saved = $state<string[]>([]);
	let start = $state(0);
	let clip = $state('');
	let still = $state('');
	let media: Blob[];
	let active = true;
	let context: AudioContext | undefined;
	function clear() {
		analysis = undefined;
		URL.revokeObjectURL(clip);
		URL.revokeObjectURL(still);
		clip = still = '';
		proposals = [];
		media = [];
	}
	onDestroy(() => {
		active = false;
		clear();
		if (context && context.state !== 'closed') void context.close();
	});

	async function choose(id: string) {
		release = id;
		detail = undefined;
		master = '';
		error = '';
		if (!id) return;
		busy = 'Loading release…';
		try {
			const result = await api.releaseDetail(id);
			if (result.label.name !== label.name) throw Error('Choose a release from this label.');
			detail = result;
			master = result.assets.find((a) => a.kind === 'master')?.id ?? '';
		} catch (e) {
			error = String(e);
		} finally {
			busy = '';
		}
	}

	async function read(file: Asset) {
		const bytes = await invoke<ArrayBuffer>('campaign_asset', { release, asset: file.id });
		const hash = await crypto.subtle.digest('SHA-256', bytes);
		if (
			Array.from(new Uint8Array(hash), (n) => n.toString(16).padStart(2, '0')).join('') !==
			file.sha256
		)
			throw Error('File changed. Attach it again.');
		return bytes;
	}

	async function render() {
		if (!detail || busy) return;
		error = '';
		const r = detail.release;
		const info = {
			artist: r.display_artist_name ?? '',
			title: r.title,
			date: r.release_date ?? '',
			genre: r.genre,
			label: detail.label.name
		};
		const audio = detail.assets.find((a) => a.kind === 'master' && a.id === master);
		const art = detail.assets.find((a) => a.kind === 'artwork');
		if (!audio || !art) return (error = 'Attach artwork and a master in the catalogue first.');
		busy = 'Analysing master…';
		try {
			const copy = propose(info, voice, link);
			context = new AudioContext({ sampleRate: 48000, latencyHint: 'playback' });
			await context.resume();
			const buffer = await context.decodeAudioData(await read(audio));
			const file = analysis?.[0];
			if (file && file.size > 2_000_000) throw Error('Choose a waveform JSON under 2 MB.');
			const peaks = file
				? waveform(JSON.parse(await file.text()), buffer.duration)
				: localPeaks(buffer);
			start = highlight(peaks, buffer.duration, length);
			const image = await createImageBitmap(new Blob([await read(art)]));
			const square = poster(image, info, false);
			const portrait = poster(image, info, true);
			image.close();
			if (!active) return;
			busy = 'Rendering ' + length + ' s of video locally…';
			const picture = await jpeg(square);
			const movie = await video(context, portrait, buffer, start, length);
			if (!active) return;
			media = [movie, picture];
			clip = URL.createObjectURL(movie);
			still = URL.createObjectURL(picture);
			proposals = copy;
		} catch (e) {
			error = String(e);
		} finally {
			if (context && context.state !== 'closed') await context.close();
			context = undefined;
			busy = '';
		}
	}

	async function save(p: Proposal) {
		if (!account || !detail || busy || saved.includes(p.stage)) return;
		const when = localToIso(p.date, p.time);
		const caption = [p.caption.trim(), p.hashtags.trim()].filter(Boolean).join('\n\n');
		if (!when || !p.caption.trim() || [...caption].length > 2200)
			return (error = 'Set a date, time and caption of up to 2,200 characters including hashtags.');
		const image = p.still && account.platform === 'instagram';
		const org = label.org_id;
		const draft = {
			org_id: org,
			id: null,
			account_id: account.id,
			scheduled_at: when,
			caption,
			release_ref: detail.release.upc
		};
		const kind = image ? 'image' : account.platform === 'instagram' ? 'reel' : 'video';
		error = '';
		busy = 'Saving ' + p.stage + '…';
		try {
			const bytes = await media[image ? 1 : 0].arrayBuffer();
			if (!active) return;
			const path = await invoke<string>('campaign_upload', bytes, { headers: { 'x-org': org } });
			if (!active) return;
			await promote.save({ ...draft, kind, media_path: path });
			saved.push(p.stage);
			await refresh();
		} catch (e) {
			error = String(e) + ' Check the drafts before retrying.';
		} finally {
			busy = '';
		}
	}
</script>

<details class="panel">
	<summary>Make a release campaign</summary>
	<p>
		Preview locally. Saving a draft sends its media to {label.name}. Approve each post separately in
		Promote.
	</p>
	{#if !clip}
		<fieldset disabled={!!busy}>
			<label>
				Release<select value={release} onchange={(e) => choose(e.currentTarget.value)}>
					<option value="">Choose a release</option>
					{#each releases.filter((r) => r.label === label.name) as r (r.id)}
						<option value={r.id}>{r.title} · {r.upc}</option>
					{/each}
				</select>
			</label>
			{#if detail}
				<label>
					Master<select bind:value={master}>
						{#each detail.assets.filter((a) => a.kind === 'master') as a (a.id)}
							<option value={a.id}>
								{detail.tracks.find((t) => t.recording.id === a.owner_id)?.recording.title}
							</option>
						{/each}
					</select>
				</label>
				<label>Length (s)<input type="number" min="15" max="30" bind:value={length} /></label>
				{#key master}
					<label>
						AudioKit waveform result (optional, otherwise analysed locally)<input
							type="file"
							accept=".json"
							bind:files={analysis}
						/>
					</label>
				{/key}
				<label>
					Label voice · opening line<input bind:value={voice} placeholder={label.name} />
				</label>
				<label>Pre-save link<input bind:value={link} placeholder="https://…" /></label>
				<button class="btn" onclick={render}>Make previews</button>
			{/if}
		</fieldset>
	{:else}
		<div class="preview">
			<!-- svelte-ignore a11y_media_has_caption (Local master excerpt with no caption file.) -->
			<video src={clip} controls playsinline aria-label="Music highlight"></video>
			<img src={still} alt="Square campaign artwork" />
			<div>
				<p>
					{length} s from {start.toFixed(1)} s · {analysis?.length
						? 'AudioKit waveform'
						: 'Local analysis'}
				</p>
				<button
					class="btn"
					disabled={!!busy}
					onclick={() => {
						clear();
						saved = [];
						error = '';
					}}
				>
					Discard local proposals
				</button>
			</div>
		</div>
		<fieldset disabled={!!busy}>
			<label>
				Destination<select bind:value={accountId}>
					<option value="">Choose a connected account</option>
					{#each accounts.filter((a) => a.connected) as a (a.id)}<option value={a.id}>
							{a.platform} @{a.handle}
						</option>{/each}
				</select>
			</label>
		</fieldset>
		{#each proposals as p (p.stage)}
			<h3>{p.stage}</h3>
			{#if saved.includes(p.stage)}<p>Draft saved. Review in Promote.</p>
			{:else}
				<fieldset disabled={!!busy}>
					<label>Proposed caption<textarea rows="4" bind:value={p.caption}></textarea></label>
					<label>Hashtags<input bind:value={p.hashtags} /></label>
					<label>Date<input type="date" bind:value={p.date} /></label>
					<label>Local time<input type="time" bind:value={p.time} /></label>
					{#if account?.platform === 'instagram'}<label>
							<input type="checkbox" bind:checked={p.still} /> Use square still
						</label>{/if}
					<button class="btn" disabled={!account} onclick={() => save(p)}>Save draft</button>
				</fieldset>
			{/if}
		{/each}
	{/if}
	{#if busy}<p role="status">{busy}</p>{/if}
	{#if error}<p role="alert">{error}</p>{/if}
</details>

<style>
	summary {
		cursor: pointer;
		font-weight: 600;
	}
	fieldset,
	.preview {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 1rem;
		border: none;
		padding: 0.75rem 0;
	}
	label {
		display: grid;
		gap: 0.3rem;
	}
	input,
	textarea,
	select {
		max-width: 100%;
		padding: 0.4rem;
		font: inherit;
		color: inherit;
		background: transparent;
		border: 1px solid currentColor;
		border-radius: 4px;
	}
	textarea {
		width: 24rem;
	}
	video,
	img {
		height: 300px;
		max-width: 100%;
		object-fit: contain;
	}
</style>
