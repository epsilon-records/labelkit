<script lang="ts">
	import { ask } from '@tauri-apps/plugin-dialog';
	import { tick } from 'svelte';
	import AssetBox from './AssetBox.svelte';
	import Credits from './Credits.svelte';
	import Field from './Field.svelte';
	import Splits from './Splits.svelte';
	import Contracts from './Contracts.svelte';
	import SplitSheet from './SplitSheet.svelte';
	import { api, clock, euDate, type Info, type ReleaseDetail } from './api';

	type Props = {
		detail: ReleaseDetail;
		info: Info;
		selected: number;
		onchange: () => void;
		onerror: (message: string) => void;
		onexport: () => void;
	};
	let { detail, info, selected = $bindable(), onchange, onerror, onexport }: Props = $props();

	const r = $derived(detail.release);
	const locked = $derived(!!r.locked_at);
	const missingPaths = $derived(new Set(detail.readiness.map((m) => m.path)));
	const blocking = $derived(detail.readiness.filter((m) => m.level === 'error'));
	const warnings = $derived(detail.readiness.filter((m) => m.level === 'warning'));
	const track = $derived(detail.tracks[selected]);
	const artwork = $derived(detail.assets.find((a) => a.kind === 'artwork'));
	const masterFor = (id: string) =>
		detail.assets.find((a) => a.kind === 'master' && a.owner_id === id);

	const saveRelease = (field: string) => async (value: string | null) => {
		await api.updateRelease(r.id, field, value);
		onchange();
	};
	const saveRecording = (id: string, field: string) => async (value: string | null) => {
		await api.updateRecording(id, field, value);
		onchange();
	};
	const has = (path: string) => missingPaths.has(path);
	const commercialModels = [
		{ value: 'streaming', label: 'Streaming' },
		{ value: 'download', label: 'Download' },
		{ value: 'streaming download', label: 'Streaming and download' }
	];

	/** Jump from a missing item to the field or file that fixes it. */
	async function jump(path: string) {
		const m = /^recordings\.([^.]+)\./.exec(path);
		if (m) {
			const index = detail.tracks.findIndex((t) => t.recording.id === m[1]);
			if (index >= 0) selected = index;
			await tick();
		}
		const target = document.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`);
		if (!target) return;
		target.scrollIntoView({ block: 'center', behavior: 'smooth' });
		target.querySelector<HTMLElement>('input, select, button')?.focus({ preventScroll: true });
	}

	let newIsrc = $state('');
	let newTitle = $state('');
	let newDisc = $state(1);
	async function addTrack(event: SubmitEvent) {
		event.preventDefault();
		try {
			await api.addTrack(r.id, newIsrc, newTitle, newDisc);
			newIsrc = '';
			newTitle = '';
			selected = detail.tracks.length;
			onchange();
		} catch (e) {
			onerror(String(e));
		}
	}

	// Follows the catalogue, and holds what is typed until it is saved.
	let dpid = $derived(detail.label.ddex_party_id ?? '');

	async function trackKeys(event: KeyboardEvent) {
		if (!detail.tracks.length) return;
		const t = detail.tracks[selected];
		if (event.altKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown') && t) {
			event.preventDefault();
			const delta = event.key === 'ArrowUp' ? -1 : 1;
			const target = detail.tracks.findIndex(
				(x) => x.disc === t.disc && x.position === t.position + delta
			);
			if (target < 0) return;
			try {
				await api.moveTrack(r.id, t.disc, t.position, delta);
				selected = target;
				onchange();
			} catch (e) {
				onerror(String(e));
			}
		} else if (event.key === 'ArrowUp' || event.key === 'k') {
			event.preventDefault();
			selected = Math.max(0, selected - 1);
		} else if (event.key === 'ArrowDown' || event.key === 'j') {
			event.preventDefault();
			selected = Math.min(detail.tracks.length - 1, selected + 1);
		} else if (event.key === 'Enter' && t) {
			event.preventDefault();
			document
				.querySelector<HTMLElement>(`[data-path="recordings.${t.recording.id}.title"] input`)
				?.focus();
		} else if ((event.key === 'Backspace' || event.key === 'Delete') && t && !locked) {
			event.preventDefault();
			const yes = await ask(
				`Take “${t.recording.title}” off this release? The recording stays in the catalogue.`,
				{
					title: 'Remove track',
					kind: 'warning',
					okLabel: 'Remove',
					cancelLabel: 'Keep'
				}
			);
			if (!yes) return;
			try {
				await api.removeTrack(r.id, t.disc, t.position);
				selected = Math.max(0, selected - 1);
				onchange();
			} catch (e) {
				onerror(String(e));
			}
		}
	}
</script>

<article class="release">
	<header>
		<div class="titles">
			<p class="eyebrow">
				{detail.label.name} · <span class="mono">{r.upc}</span> · {r.release_type}
				{#if r.release_date}· {euDate(r.release_date)}{/if}
			</p>
			<h1>{r.title}{r.version_title ? ` (${r.version_title})` : ''}</h1>
			<p class="artist">{r.display_artist_name ?? 'No display artist yet'}</p>
		</div>
		<div class="actions">
			{#if locked}
				<span class="badge locked">Sent · locked</span>
			{:else if blocking.length}
				<span class="badge bad">{blocking.length} to fix</span>
			{:else}
				<span class="badge ok">Ready</span>
			{/if}
			<button type="button" class="btn primary" onclick={onexport}>
				Export ERN <kbd>⌘E</kbd>
			</button>
		</div>
	</header>

	{#if detail.readiness.length}
		<section class="todo" aria-labelledby="todo-h">
			<h2 id="todo-h">Before stores</h2>
			<ul>
				{#each [...blocking, ...warnings] as item, i (i)}
					<li class={item.level}>
						<button type="button" onclick={() => jump(item.path)}>
							<span class="target">{item.target}</span>
							{item.message}
						</button>
					</li>
				{/each}
			</ul>
		</section>
	{/if}

	<div class="top">
		<AssetBox
			kind="artwork"
			ownerKind="release"
			ownerId={r.id}
			asset={artwork}
			path="release.artwork"
			disabled={locked}
			{onchange}
			{onerror}
		/>
		<section class="label" aria-labelledby="label-h">
			<h2 id="label-h">Label</h2>
			<p>{detail.label.name}</p>
			<div
				class="field-row"
				class:missing={has('label.ddex_party_id')}
				data-path="label.ddex_party_id"
			>
				<label for="dpid">DDEX party ID (sender)</label>
				<input
					id="dpid"
					class="mono"
					bind:value={dpid}
					placeholder="PADPIDA…"
					spellcheck="false"
					autocomplete="off"
					onblur={async () => {
						if (dpid === (detail.label.ddex_party_id ?? '')) return;
						try {
							await api.setLabelDpid(detail.label.id, dpid || null);
							onchange();
						} catch (e) {
							onerror(String(e));
							dpid = detail.label.ddex_party_id ?? '';
						}
					}}
				/>
			</div>
		</section>
	</div>

	<section aria-labelledby="facts-h">
		<h2 id="facts-h">Release</h2>
		<div class="grid">
			<Field
				label="Title"
				value={r.title}
				path="release.title"
				missing={has('release.title')}
				disabled={locked}
				onsave={saveRelease('title')}
			/>
			<Field
				label="Version"
				value={r.version_title}
				path="release.version_title"
				missing={has('release.version_title')}
				disabled={locked}
				onsave={saveRelease('version_title')}
			/>
			<Field
				label="Display artist"
				value={r.display_artist_name}
				path="release.display_artist_name"
				missing={has('release.display_artist_name')}
				disabled={locked}
				onsave={saveRelease('display_artist_name')}
			/>
			<Field
				label="Type"
				kind="select"
				options={['single', 'ep', 'album', 'compilation']}
				value={r.release_type}
				path="release.release_type"
				missing={has('release.release_type')}
				disabled={locked}
				onsave={saveRelease('release_type')}
			/>
			<Field
				label="Release date"
				kind="date"
				value={r.release_date}
				path="release.release_date"
				missing={has('release.release_date')}
				disabled={locked}
				onsave={saveRelease('release_date')}
			/>
			<Field
				label="Original release date"
				kind="date"
				value={r.original_release_date}
				path="release.original_release_date"
				missing={has('release.original_release_date')}
				disabled={locked}
				onsave={saveRelease('original_release_date')}
			/>
			<Field
				label="Genre"
				value={r.genre}
				path="release.genre"
				missing={has('release.genre')}
				disabled={locked}
				onsave={saveRelease('genre')}
			/>
			<Field
				label="Subgenre"
				value={r.subgenre}
				path="release.subgenre"
				missing={has('release.subgenre')}
				disabled={locked}
				onsave={saveRelease('subgenre')}
			/>
			<Field
				label="Explicit content"
				kind="select"
				options={info.parental_warnings}
				value={r.parental_warning}
				path="release.parental_warning"
				missing={has('release.parental_warning')}
				disabled={locked}
				onsave={saveRelease('parental_warning')}
			/>
			<Field
				label="Metadata language"
				value={r.metadata_language}
				path="release.metadata_language"
				placeholder="en"
				mono
				missing={has('release.metadata_language')}
				disabled={locked}
				onsave={saveRelease('metadata_language')}
			/>
			<Field
				label="Catalogue number"
				value={r.catalog_number}
				path="release.catalog_number"
				mono
				missing={has('release.catalog_number')}
				hint={has('release.catalog_number') ? 'Not exported until its namespace is agreed.' : ''}
				disabled={locked}
				onsave={saveRelease('catalog_number')}
			/>
			<div class="pair">
				<Field
					label="℗ year"
					kind="year"
					value={r.p_line_year?.toString() ?? null}
					path="release.p_line_year"
					mono
					disabled={locked}
					onsave={saveRelease('p_line_year')}
				/>
				<Field
					label="℗ line"
					value={r.p_line_text}
					path="release.p_line_text"
					missing={has('release.p_line_text')}
					disabled={locked}
					onsave={saveRelease('p_line_text')}
				/>
			</div>
			<div class="pair">
				<Field
					label="© year"
					kind="year"
					value={r.c_line_year?.toString() ?? null}
					path="release.c_line_year"
					mono
					disabled={locked}
					onsave={saveRelease('c_line_year')}
				/>
				<Field
					label="© line"
					value={r.c_line_text}
					path="release.c_line_text"
					missing={has('release.c_line_text')}
					disabled={locked}
					onsave={saveRelease('c_line_text')}
				/>
			</div>
		</div>
		<h3>Deal terms</h3>
		<div class="grid">
			<Field
				label="Territories"
				value={r.deal_territories}
				path="release.deal_territories"
				placeholder="Worldwide"
				hint="Worldwide, or two-letter country codes such as NL BE DE."
				missing={has('release.deal_territories')}
				disabled={locked}
				onsave={saveRelease('deal_territories')}
			/>
			<Field
				label="Start date"
				kind="date"
				value={r.deal_start_date}
				path="release.deal_start_date"
				hint="The first day stores may offer the release."
				missing={has('release.deal_start_date')}
				disabled={locked}
				onsave={saveRelease('deal_start_date')}
			/>
			<Field
				label="Offered as"
				kind="select"
				options={commercialModels}
				value={r.deal_commercial_models}
				path="release.deal_commercial_models"
				missing={has('release.deal_commercial_models')}
				disabled={locked}
				onsave={saveRelease('deal_commercial_models')}
			/>
		</div>
		<h3>Release artists</h3>
		<Credits
			ownerKind="release"
			ownerId={r.id}
			credits={detail.credits}
			roles={info.credit_roles}
			path="release.artists"
			missing={has('release.artists')}
			disabled={locked}
			{onchange}
			{onerror}
		/>
		<h3>Royalty splits</h3>
		<Splits releaseId={r.id} {onerror} />
		{#key r.id}
			<Contracts label={detail.label.id} release={r.id} />
			<SplitSheet label={detail.label.id} release={r.id} />
		{/key}
	</section>

	<section aria-labelledby="tracks-h" data-path="tracks">
		<h2 id="tracks-h">
			Tracks <span class="count">{detail.tracks.length}</span>
			<span class="keys">↑↓ select · ⏎ edit · ⌥↑↓ move · ⌫ remove</span>
		</h2>
		<div
			class="tracks"
			role="listbox"
			tabindex="0"
			aria-label="Tracks"
			aria-activedescendant={track ? `track-${selected}` : undefined}
			onkeydown={trackKeys}
		>
			{#each detail.tracks as t, i (t.recording.id + t.disc + ':' + t.position)}
				{@const master = masterFor(t.recording.id)}
				{@const bad = [...missingPaths].some((p) => p.startsWith(`recordings.${t.recording.id}.`))}
				<div
					id="track-{i}"
					class="row"
					class:sel={i === selected}
					role="option"
					aria-selected={i === selected}
					tabindex="-1"
					onclick={() => (selected = i)}
					onkeydown={() => {}}
				>
					<span class="pos mono">
						{t.disc > 1 || detail.tracks.some((x) => x.disc > 1) ? `${t.disc}.` : ''}{t.position}
					</span>
					<span class="t">
						{t.recording.title}{t.recording.version_title ? ` (${t.recording.version_title})` : ''}
						<small>{t.recording.display_artist_name ?? ''}</small>
					</span>
					<span class="mono isrc">{t.recording.isrc}</span>
					<span class="mono">{clock(t.recording.duration_ms)}</span>
					<span
						class="dot"
						class:ok={master && !master.report.findings.some((f) => f.level === 'error')}
						class:bad={!master || master.report.findings.some((f) => f.level === 'error')}
						title={master ? 'Master attached' : 'No master'}
					>
						♪
					</span>
					<span class="dot" class:bad title={bad ? 'Needs work' : 'Complete'}>
						{bad ? '!' : '✓'}
					</span>
				</div>
			{:else}
				<p class="empty">No tracks yet. Add one below, or import the release's ERN file.</p>
			{/each}
		</div>

		{#if !locked}
			<form class="add" onsubmit={addTrack}>
				<input
					bind:value={newIsrc}
					class="mono"
					placeholder="ISRC"
					aria-label="ISRC"
					spellcheck="false"
					autocomplete="off"
				/>
				<input bind:value={newTitle} placeholder="Title" aria-label="Title" autocomplete="off" />
				<input
					type="number"
					min="1"
					bind:value={newDisc}
					aria-label="Disc"
					class="disc"
					title="Disc"
				/>
				<button class="btn" type="submit">Add track</button>
			</form>
		{/if}
	</section>

	{#if track}
		{@const rec = track.recording}
		{@const p = `recordings.${rec.id}`}
		<section class="track-edit" aria-labelledby="track-h">
			<h2 id="track-h">
				Track {track.disc > 1 ? `${track.disc}.` : ''}{track.position}:
				{rec.title}
				<span class="mono small">{rec.isrc}</span>
			</h2>
			<div class="top">
				<AssetBox
					kind="master"
					ownerKind="recording"
					ownerId={rec.id}
					asset={masterFor(rec.id)}
					path="{p}.master"
					disabled={locked}
					{onchange}
					{onerror}
				/>
				<div class="grid">
					<Field
						label="Title"
						value={rec.title}
						path="{p}.title"
						missing={has(`${p}.title`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'title')}
					/>
					<Field
						label="Version"
						value={rec.version_title}
						path="{p}.version_title"
						missing={has(`${p}.version_title`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'version_title')}
					/>
					<Field
						label="Display artist"
						value={rec.display_artist_name}
						path="{p}.display_artist_name"
						missing={has(`${p}.display_artist_name`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'display_artist_name')}
					/>
					<Field
						label="Duration"
						kind="clock"
						value={rec.duration_ms ? clock(rec.duration_ms) : null}
						path="{p}.duration_ms"
						mono
						missing={has(`${p}.duration_ms`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'duration_ms')}
					/>
					<Field
						label="Recording type"
						kind="select"
						options={info.recording_types}
						value={rec.recording_type}
						path="{p}.recording_type"
						missing={has(`${p}.recording_type`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'recording_type')}
					/>
					<Field
						label="Explicit content"
						kind="select"
						options={info.parental_warnings}
						value={rec.parental_warning}
						path="{p}.parental_warning"
						missing={has(`${p}.parental_warning`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'parental_warning')}
					/>
					<Field
						label="AI use"
						kind="select"
						options={['none', 'partly', 'all']}
						value={rec.ai_use}
						path="{p}.ai_use"
						hint="Leave empty if not declared; empty is never exported as “none”."
						disabled={locked}
						onsave={saveRecording(rec.id, 'ai_use')}
					/>
					<Field
						label="Metadata language"
						value={rec.metadata_language}
						path="{p}.metadata_language"
						mono
						placeholder="same as release"
						missing={has(`${p}.metadata_language`)}
						disabled={locked}
						onsave={saveRecording(rec.id, 'metadata_language')}
					/>
					<Field
						label="Genre (track)"
						value={rec.genre}
						path="{p}.genre"
						missing={has(`${p}.genre`)}
						hint={has(`${p}.genre`)
							? 'Track genre and subgenre are not exported yet; clear both.'
							: ''}
						disabled={locked}
						onsave={saveRecording(rec.id, 'genre')}
					/>
					<Field
						label="Subgenre (track)"
						value={rec.subgenre}
						path="{p}.subgenre"
						missing={has(`${p}.genre`) && !!rec.subgenre}
						disabled={locked}
						onsave={saveRecording(rec.id, 'subgenre')}
					/>
					<div class="pair">
						<Field
							label="℗ year"
							kind="year"
							value={rec.p_line_year?.toString() ?? null}
							path="{p}.p_line_year"
							mono
							disabled={locked}
							onsave={saveRecording(rec.id, 'p_line_year')}
						/>
						<Field
							label="℗ line"
							value={rec.p_line_text}
							path="{p}.p_line_text"
							missing={has(`${p}.p_line_text`)}
							disabled={locked}
							onsave={saveRecording(rec.id, 'p_line_text')}
						/>
					</div>
					<div class="pair">
						<Field
							label="© year"
							kind="year"
							value={rec.c_line_year?.toString() ?? null}
							path="{p}.c_line_year"
							mono
							disabled={locked}
							onsave={saveRecording(rec.id, 'c_line_year')}
						/>
						<Field
							label="© line"
							value={rec.c_line_text}
							path="{p}.c_line_text"
							missing={has(`${p}.c_line_text`)}
							hint="Kept in the catalogue; ERN has no © line on a recording."
							disabled={locked}
							onsave={saveRecording(rec.id, 'c_line_text')}
						/>
					</div>
				</div>
			</div>
			<h3>Track artists and contributors</h3>
			<Credits
				ownerKind="recording"
				ownerId={rec.id}
				credits={track.artists}
				roles={info.credit_roles}
				path="{p}.artists"
				missing={has(`${p}.artists`)}
				disabled={locked}
				{onchange}
				{onerror}
			/>
		</section>
	{/if}
</article>

<style>
	.release {
		display: grid;
		gap: var(--space-6);
		padding: var(--space-5) var(--space-6) var(--space-8);
		max-width: 1100px;
	}
	header {
		display: flex;
		gap: var(--space-5);
		align-items: flex-start;
		justify-content: space-between;
	}
	h1 {
		font-size: var(--step-4);
		line-height: var(--leading-tight);
		margin: var(--space-1) 0;
	}
	h2 {
		font-size: var(--step-1);
		margin: 0 0 var(--space-3);
		display: flex;
		align-items: baseline;
		gap: var(--space-2);
	}
	h3 {
		font-size: var(--step-0);
		margin: var(--space-5) 0 var(--space-2);
	}
	.eyebrow,
	.artist {
		margin: 0;
		color: var(--muted);
	}
	.artist {
		font-size: var(--step-1);
		color: var(--text);
	}
	.mono {
		font-family: var(--font-mono);
	}
	.small {
		font-size: var(--step--1);
		font-weight: var(--weight-base);
	}
	.actions {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		flex-shrink: 0;
	}
	.badge {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		padding: 2px var(--space-2);
		font-weight: var(--weight-heading);
		color: #000;
	}
	.badge.ok {
		background: var(--ok-fill);
	}
	.badge.bad {
		background: var(--danger-fill);
	}
	.badge.locked {
		background: var(--warn-fill);
	}
	kbd {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		opacity: 0.75;
	}
	.todo {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		box-shadow: var(--shadow);
		padding: var(--space-4);
	}
	.todo ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: 2px;
		max-height: 260px;
		overflow: auto;
	}
	.todo button {
		font: inherit;
		color: var(--text);
		text-align: left;
		width: 100%;
		background: none;
		border: 0;
		border-left: 6px solid var(--danger-fill);
		padding: 4px var(--space-2);
		cursor: pointer;
		border-radius: 0;
	}
	.todo li.warning button {
		border-left-color: var(--warn-fill);
	}
	.todo button:hover {
		background: var(--surface-2);
	}
	.target {
		font-weight: var(--weight-heading);
		margin-right: var(--space-2);
	}
	.top {
		display: grid;
		grid-template-columns: minmax(240px, 320px) 1fr;
		gap: var(--space-4);
		align-items: start;
	}
	.label p {
		margin: 0 0 var(--space-2);
	}
	.field-row {
		display: grid;
		gap: var(--space-1);
		max-width: 320px;
	}
	.field-row label {
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
		color: var(--muted);
	}
	.field-row.missing label::after {
		content: ' · missing';
		color: var(--danger);
	}
	.label .missing input {
		background: color-mix(in srgb, var(--danger-fill) 14%, var(--surface));
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
		gap: var(--space-3) var(--space-4);
		align-items: start;
	}
	.pair {
		display: grid;
		grid-template-columns: 80px 1fr;
		gap: var(--space-2);
		align-items: start;
		grid-column: span 2;
	}
	.count {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		padding: 0 var(--space-1);
		background: var(--accent);
		color: var(--on-accent);
	}
	.keys {
		margin-left: auto;
		font-family: var(--font-mono);
		font-size: var(--step--1);
		font-weight: var(--weight-base);
		color: var(--muted);
	}
	.tracks {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		overflow: hidden;
	}
	.tracks:focus-visible {
		outline: var(--focus-width) solid var(--focus-color);
		outline-offset: var(--focus-offset);
	}
	.row {
		display: grid;
		grid-template-columns: 44px 1fr 150px 64px 28px 28px;
		gap: var(--space-2);
		align-items: center;
		padding: 6px var(--space-3);
		border-bottom: 1px solid color-mix(in srgb, var(--line) 20%, transparent);
		cursor: default;
	}
	.row:last-child {
		border-bottom: 0;
	}
	.row.sel {
		background: var(--accent);
		color: var(--on-accent);
	}
	.row .t small {
		display: block;
		color: inherit;
		opacity: 0.75;
	}
	.pos {
		text-align: right;
	}
	.isrc {
		font-size: var(--step--1);
	}
	.dot {
		text-align: center;
		font-weight: var(--weight-heading);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		color: #000;
		background: var(--ok-fill);
	}
	.dot.bad {
		background: var(--danger-fill);
	}
	.empty {
		margin: 0;
		padding: var(--space-4);
		color: var(--muted);
	}
	.add {
		display: flex;
		gap: var(--space-2);
		margin-top: var(--space-3);
	}
	.add input {
		font: inherit;
		color: var(--text);
		background: var(--surface);
		border: var(--border-width) solid var(--line-control);
		border-radius: var(--radius-sm);
		padding: 4px var(--space-2);
		min-width: 0;
		flex: 1;
	}
	.add input.mono {
		flex: 0 0 160px;
	}
	.add .disc {
		flex: 0 0 64px;
	}
	.label input {
		font: inherit;
		font-family: var(--font-mono);
		color: var(--text);
		background: var(--surface);
		border: var(--border-width) solid var(--line-control);
		border-radius: var(--radius-sm);
		padding: 6px var(--space-2);
	}
	input:focus-visible,
	button:focus-visible {
		outline: var(--focus-width) solid var(--focus-color);
		outline-offset: var(--focus-offset);
	}
	.track-edit {
		border-top: var(--border-width) solid var(--line);
		padding-top: var(--space-5);
	}
</style>
