<script lang="ts">
	import { getCurrentWebview } from '@tauri-apps/api/webview';
	import { open, save } from '@tauri-apps/plugin-dialog';
	import { onMount, tick } from 'svelte';
	import ReleaseView from './lib/ReleaseView.svelte';
	import Uploads from './lib/Uploads.svelte';
	import { worker, list, type Transfer } from './lib/uploads';
	import RoyaltiesView from './lib/RoyaltiesView.svelte';
	import PromoteView from './lib/PromoteView.svelte';
	import {
		api,
		euDate,
		type Finding,
		type ImportPreview,
		type Info,
		type ReleaseDetail,
		type ReleaseSummary
	} from './lib/api';

	type Props = { account: string | null; offline: boolean; onsignout: () => Promise<void> };
	let { account, offline, onsignout }: Props = $props();

	async function signOut() {
		try {
			await onsignout();
		} catch (e) {
			toast(`Couldn't sign out: ${e}. Try again.`);
		}
	}

	let info = $state<Info | null>(null);
	let query = $state('');
	let releases = $state<ReleaseSummary[]>([]);
	let current = $state(0);
	let detail = $state<ReleaseDetail | null>(null);
	let selectedTrack = $state(0);
	let toasts = $state<{ id: number; text: string; kind: 'error' | 'ok' }[]>([]);
	let dragging = $state(false);
	let transfers = $state<Transfer[]>([]);
	onMount(() =>
		worker(
			(rows) => (transfers = rows),
			(msg) => toast(msg)
		)
	);
	let theme = $state(localStorage.getItem('theme') ?? 'light');
	let searchEl = $state<HTMLInputElement>();
	let listEl = $state<HTMLElement>();
	let mode = $state<'catalogue' | 'royalties' | 'promote'>('catalogue');

	$effect(() => {
		if (theme === 'light') document.documentElement.removeAttribute('data-theme');
		else document.documentElement.dataset.theme = theme;
		localStorage.setItem('theme', theme);
	});

	let toastId = 0;
	function toast(text: string, kind: 'error' | 'ok' = 'error') {
		const id = ++toastId;
		toasts = [...toasts, { id, text, kind }];
		setTimeout(() => (toasts = toasts.filter((t) => t.id !== id)), kind === 'error' ? 8000 : 4000);
	}

	async function loadList(keep?: string) {
		releases = await api.listReleases(query);
		if (keep) {
			const i = releases.findIndex((r) => r.id === keep);
			if (i >= 0) current = i;
		}
		current = Math.min(current, Math.max(0, releases.length - 1));
	}

	async function loadDetail() {
		const r = releases[current];
		detail = r ? await api.releaseDetail(r.id) : null;
		if (detail) selectedTrack = Math.min(selectedTrack, Math.max(0, detail.tracks.length - 1));
	}

	/** After any edit: reload the open release and the list's counts. */
	async function refresh() {
		const id = detail?.release.id;
		try {
			await loadList(id);
			await loadDetail();
			info = await api.info();
		} catch (e) {
			toast(String(e));
		}
	}

	async function choose(i: number) {
		if (i < 0 || i >= releases.length) return;
		current = i;
		selectedTrack = 0;
		await loadDetail();
		document.getElementById(`rel-${i}`)?.scrollIntoView({ block: 'nearest' });
	}

	let searchTimer: ReturnType<typeof setTimeout>;
	function search() {
		clearTimeout(searchTimer);
		searchTimer = setTimeout(async () => {
			await loadList();
			current = 0;
			await loadDetail();
		}, 120);
	}

	function listKeys(event: KeyboardEvent) {
		if (event.key === 'ArrowDown' || event.key === 'j') {
			event.preventDefault();
			choose(current + 1);
		} else if (event.key === 'ArrowUp' || event.key === 'k') {
			event.preventDefault();
			choose(current - 1);
		} else if (event.key === 'Enter') {
			event.preventDefault();
			document.querySelector<HTMLElement>('[data-path="release.title"] input')?.focus();
		}
	}

	// ---- import ----
	let importing = $state<ImportPreview | null>(null);
	async function importFiles(paths?: string[]) {
		if (!paths) {
			const picked = await open({
				multiple: true,
				filters: [{ name: 'DDEX ERN message', extensions: ['xml'] }]
			});
			if (!picked) return;
			paths = Array.isArray(picked) ? picked : [picked];
		}
		try {
			importing = await api.importPreview(paths);
		} catch (e) {
			toast(String(e));
		}
	}
	async function applyImport() {
		try {
			const s = await api.importApply();
			importing = null;
			toast(
				`Imported ${s.releases_added} release(s) and ${s.recordings_added} recording(s)` +
					(s.releases_existing ? `; ${s.releases_existing} already in the catalogue` : '') +
					'.',
				'ok'
			);
			await refresh();
		} catch (e) {
			toast(String(e));
		}
	}
	async function cancelImport() {
		await api.importCancel();
		importing = null;
	}

	// ---- new release ----
	let creating = $state(false);
	let form = $state({ label: '', upc: '', title: '', type: 'single' });
	async function openCreate() {
		form = { label: info?.labels[0]?.name ?? '', upc: '', title: '', type: 'single' };
		creating = true;
		await tick();
		document.getElementById('new-upc')?.focus();
	}
	async function create(event: SubmitEvent) {
		event.preventDefault();
		try {
			const id = await api.createRelease(form.label, form.upc, form.title, form.type);
			creating = false;
			query = '';
			await loadList(id);
			await loadDetail();
			info = await api.info();
		} catch (e) {
			toast(String(e));
		}
	}

	// ---- export ----
	let exporting = $state(false);
	let recipient = $state(localStorage.getItem('recipientDpid') ?? '');
	let exportFindings = $state<Finding[] | null>(null);
	async function openExport() {
		if (!detail) return;
		exporting = true;
		exportFindings = null;
		await checkExport();
	}
	async function checkExport() {
		if (!detail) return;
		const r = await api.exportErn(detail.release.id, recipient, null);
		exportFindings = r.findings;
	}
	async function writeExport() {
		if (!detail) return;
		localStorage.setItem('recipientDpid', recipient);
		const path = await save({
			defaultPath: `${detail.release.upc}.xml`,
			filters: [{ name: 'DDEX ERN 4.3.2', extensions: ['xml'] }]
		});
		if (!path) return;
		try {
			const r = await api.exportErn(detail.release.id, recipient, path);
			if (r.findings.length) {
				exportFindings = r.findings;
				return;
			}
			exporting = false;
			toast(`Saved ${r.path}`, 'ok');
		} catch (e) {
			toast(String(e));
		}
	}

	// ---- drag and drop: masters, covers and ERN files ----
	async function dropped(paths: string[]) {
		// Everything in one drop goes to the release open when it was dropped, even while an
		// import in the same drop is being reviewed.
		const target = detail;
		const trackIndex = selectedTrack;
		const xml = paths.filter((p) => /\.xml$/i.test(p));
		if (xml.length) await importFiles(xml);
		const files = paths.filter((p) => !/\.xml$/i.test(p));
		if (!files.length) return;
		if (!target) {
			toast('Open a release first, then drop its masters and cover onto it.');
			return;
		}
		let attached = 0;
		for (const path of files) {
			const name = path.split(/[\\/]/).pop() ?? path;
			try {
				if (/\.(jpe?g|png)$/i.test(path)) {
					await api.attachFile('release', target.release.id, path);
				} else if (/\.wave?$/i.test(path)) {
					// A file named after a track's ISRC goes to that track; otherwise the selected one.
					const compact = name.toUpperCase().replace(/[-\s]/g, '');
					const byIsrc = target.tracks.find((t) => compact.includes(t.recording.isrc));
					const track =
						byIsrc ??
						(files.filter((f) => /\.wave?$/i.test(f)).length === 1
							? target.tracks[trackIndex]
							: undefined);
					if (!track) {
						toast(`${name}: name the file with the track's ISRC, or drop masters one at a time.`);
						continue;
					}
					await api.attachFile('recording', track.recording.id, path);
				} else {
					toast(`${name}: drop WAV masters, JPEG or PNG covers, or ERN .xml files.`);
					continue;
				}
				attached++;
			} catch (e) {
				toast(`${name}: ${e}`);
			}
		}
		if (attached) toast(`Checked and attached ${attached} file(s).`, 'ok');
		await refresh();
	}

	function globalKeys(event: KeyboardEvent) {
		const mod = event.metaKey || event.ctrlKey;
		const typing = (event.target as HTMLElement).closest('input, select, textarea');
		if (event.key === 'Escape') {
			if (importing) cancelImport();
			creating = false;
			exporting = false;
			return;
		}
		if (mod && event.key.toLowerCase() === 'f') {
			event.preventDefault();
			searchEl?.focus();
		} else if (mod && event.key.toLowerCase() === 'i') {
			event.preventDefault();
			importFiles();
		} else if (mod && event.key.toLowerCase() === 'n') {
			event.preventDefault();
			openCreate();
		} else if (mod && event.key.toLowerCase() === 'e') {
			event.preventDefault();
			openExport();
		} else if (mod && event.key === '1') {
			event.preventDefault();
			mode = 'catalogue';
		} else if (mod && event.key === '2') {
			event.preventDefault();
			mode = 'royalties';
		} else if (mod && event.key === '3') {
			event.preventDefault();
			mode = 'promote';
		} else if (mod && event.key.toLowerCase() === 'l') {
			event.preventDefault();
			listEl?.focus();
		} else if (!typing && event.key === '/') {
			event.preventDefault();
			searchEl?.focus();
		}
	}

	onMount(() => {
		let unlisten: (() => void) | undefined;
		// Signing out can unmount the app before the listener is registered; drop it then too.
		let disposed = false;
		(async () => {
			try {
				info = await api.info();
				await loadList();
				await loadDetail();
				const stop = await getCurrentWebview().onDragDropEvent((event) => {
					const p = event.payload;
					if (p.type === 'enter' || p.type === 'over') dragging = true;
					else if (p.type === 'leave') dragging = false;
					else if (p.type === 'drop') {
						dragging = false;
						dropped(p.paths);
					}
				});
				if (disposed) stop();
				else unlisten = stop;
			} catch (e) {
				toast(String(e));
			}
		})();
		return () => {
			disposed = true;
			unlisten?.();
		};
	});
</script>

<svelte:window onkeydown={globalKeys} />

<div class="app">
	<header class="bar">
		<div class="brand"><span class="mark" aria-hidden="true"></span>LabelKit</div>
		<div class="modes" role="tablist" aria-label="Area">
			<button
				type="button"
				role="tab"
				aria-selected={mode === 'catalogue'}
				class:on={mode === 'catalogue'}
				onclick={() => (mode = 'catalogue')}
			>
				Catalogue <kbd>⌘1</kbd>
			</button>
			<button
				type="button"
				role="tab"
				aria-selected={mode === 'royalties'}
				class:on={mode === 'royalties'}
				onclick={() => (mode = 'royalties')}
			>
				Royalties <kbd>⌘2</kbd>
			</button>
			<button
				type="button"
				role="tab"
				aria-selected={mode === 'promote'}
				class:on={mode === 'promote'}
				onclick={() => (mode = 'promote')}
			>
				Promote <kbd>⌘3</kbd>
			</button>
		</div>
		<input
			class="search"
			type="search"
			placeholder="Search title, artist, UPC or catalogue number   /"
			aria-label="Search releases"
			bind:this={searchEl}
			bind:value={query}
			oninput={search}
			onkeydown={(e) => {
				if (e.key === 'ArrowDown' || e.key === 'Enter') {
					e.preventDefault();
					listEl?.focus();
				}
			}}
		/>
		<button class="btn" type="button" onclick={() => importFiles()}>
			Import ERN <kbd>⌘I</kbd>
		</button>
		<button class="btn" type="button" onclick={openCreate}>New release <kbd>⌘N</kbd></button>
		<select class="theme" bind:value={theme} aria-label="Theme">
			<option value="light">Light</option>
			<option value="dark">Dark</option>
			<option value="system">System</option>
		</select>
		<div class="account">
			{#if offline}<span
					class="offline"
					title="Signed in on this computer; LabelKit reconnects to your account when you're back online"
				>
					Offline
				</span>{/if}
			<span class="who" title={account ?? ''}>{account}</span>
			<button class="btn small" type="button" onclick={signOut}>Sign out</button>
		</div>
	</header>

	{#if mode === 'royalties'}
		<main class="full">
			<RoyaltiesView onerror={(m) => toast(m)} onok={(m) => toast(m, 'ok')} />
		</main>
	{:else if mode === 'promote'}
		<main class="full">
			<PromoteView onerror={(m) => toast(m)} onok={(m) => toast(m, 'ok')} />
		</main>
	{:else}
		<nav class="list" aria-label="Releases">
			<div
				class="items"
				role="listbox"
				tabindex="0"
				aria-label="Releases"
				aria-activedescendant={releases.length ? `rel-${current}` : undefined}
				bind:this={listEl}
				onkeydown={listKeys}
			>
				{#each releases as r, i (r.id)}
					<div
						id="rel-{i}"
						class="item"
						class:sel={i === current}
						role="option"
						aria-selected={i === current}
						tabindex="-1"
						onclick={() => choose(i)}
						onkeydown={() => {}}
					>
						<div class="line1">
							<strong>{r.title}</strong>
							{#if r.missing}
								<span class="pill bad" title="Things to fix before stores">{r.missing}</span>
							{:else}
								<span class="pill ok" title="Ready for stores">✓</span>
							{/if}
						</div>
						<div class="line2">{r.display_artist_name ?? '—'}</div>
						<div class="line3">
							<span class="mono">{r.catalog_number ?? r.upc}</span>
							<span>{r.release_type} · {r.tracks} tr</span>
							<span>{euDate(r.release_date)}</span>
						</div>
					</div>
				{:else}
					<div class="none">
						{#if query}
							Nothing matches “{query}”.
						{:else}
							<p><strong>Your catalogue is empty.</strong></p>
							<p>Drop your distributor's ERN .xml files anywhere in this window, or press ⌘I.</p>
							<p>Or start a release by hand with ⌘N.</p>
						{/if}
					</div>
				{/each}
			</div>
			<footer class="foot">
				{releases.length} release(s) · on this computer
				{#if info}<span title={info.path}>· v{info.version}</span>{/if}
			</footer>
		</nav>

		<main>
			{#if detail && info}
				<!-- A new view per release, so nothing typed for one carries over to the next. -->
				{#key detail.release.id}
					<Uploads
						{detail}
						rows={transfers}
						onerror={(msg) => toast(msg)}
						refresh={async () => {
							transfers = await list();
						}}
					/>
					<ReleaseView
						{detail}
						{info}
						bind:selected={selectedTrack}
						onchange={refresh}
						onerror={(m) => toast(m)}
						onexport={openExport}
					/>
				{/key}
			{:else}
				<div class="welcome">
					<h1>Your label's catalogue, on your computer.</h1>
					<p>
						LabelKit works offline. Import ERN files from your distributor, fix what stores need,
						check masters and covers, and export DDEX ERN 4.3.2.
					</p>
					<ul class="keys">
						<li><kbd>⌘I</kbd> import ERN</li>
						<li><kbd>⌘N</kbd> new release</li>
						<li><kbd>/</kbd> search</li>
						<li><kbd>⌘L</kbd> release list</li>
						<li><kbd>⌘E</kbd> export</li>
					</ul>
				</div>
			{/if}
		</main>
	{/if}
</div>

{#if dragging}
	<div class="drop" aria-hidden="true">
		<p>Drop WAV masters, the cover, or ERN .xml files</p>
	</div>
{/if}

{#if importing}
	<div class="scrim">
		<div class="dialog" role="dialog" aria-modal="true" aria-labelledby="imp-h">
			<h2 id="imp-h">Import from ERN</h2>
			{#if importing.releases.length}
				<p>
					{importing.releases.length} release(s), {importing.recordings} recording(s),
					{importing.parties} artist(s) for {importing.labels.join(', ')}. Releases and recordings
					already in the catalogue are kept as they are.
				</p>
				<ul class="rels">
					{#each importing.releases as [upc, title, artist, tracks] (upc)}
						<li>
							<span class="mono">{upc}</span> <strong>{title}</strong>
							{artist ? `· ${artist}` : ''} · {tracks} track(s)
						</li>
					{/each}
				</ul>
			{/if}
			{#if importing.issues.length}
				<h3>{importing.issues.length} note(s)</h3>
				<ul class="issues">
					{#each importing.issues as issue, i (i)}
						<li class={issue.level}>{issue.message}</li>
					{/each}
				</ul>
			{/if}
			<div class="buttons">
				<button class="btn" type="button" onclick={cancelImport}>Cancel</button>
				<button
					class="btn primary"
					type="button"
					disabled={!importing.can_apply}
					onclick={applyImport}
				>
					Import
				</button>
			</div>
		</div>
	</div>
{/if}

{#if creating}
	<div class="scrim">
		<div class="dialog" role="dialog" aria-modal="true" aria-labelledby="new-h">
			<form class="dialog-form" onsubmit={create}>
				<h2 id="new-h">New release</h2>
				<label>
					Label
					<input list="labels" bind:value={form.label} required autocomplete="off" />
					<datalist id="labels">
						{#each info?.labels ?? [] as l (l.id)}<option value={l.name}></option>{/each}
					</datalist>
				</label>
				<label>
					UPC / EAN
					<input
						id="new-upc"
						class="mono"
						bind:value={form.upc}
						required
						inputmode="numeric"
						autocomplete="off"
					/>
				</label>
				<label>Title <input bind:value={form.title} required autocomplete="off" /></label>
				<label>
					Type
					<select bind:value={form.type}>
						<option value="single">single</option>
						<option value="ep">ep</option>
						<option value="album">album</option>
						<option value="compilation">compilation</option>
					</select>
				</label>
				<div class="buttons">
					<button class="btn" type="button" onclick={() => (creating = false)}>Cancel</button>
					<button class="btn primary" type="submit">Create</button>
				</div>
			</form>
		</div>
	</div>
{/if}

{#if exporting && detail}
	<div class="scrim">
		<div class="dialog wide" role="dialog" aria-modal="true" aria-labelledby="exp-h">
			<h2 id="exp-h">Export DDEX ERN 4.3.2</h2>
			<p class="note">
				A test message for checking with partners. Delivery to stores comes with the distribution
				partner; this file is not a delivery.
			</p>
			<label>
				Sender (the label's DDEX party ID)
				<input
					class="mono"
					value={detail.label.ddex_party_id ?? 'Not set: add it on the release'}
					disabled
				/>
			</label>
			<label>
				Recipient DDEX party ID
				<input
					class="mono"
					bind:value={recipient}
					placeholder="PADPIDA…"
					onblur={checkExport}
					spellcheck="false"
					autocomplete="off"
				/>
			</label>
			{#if exportFindings === null}
				<p>Checking…</p>
			{:else if exportFindings.length}
				<h3>{exportFindings.length} thing(s) to fix first</h3>
				<ul class="issues">
					{#each exportFindings as f, i (i)}
						<li class="error"><strong>{f.target}:</strong> {f.message}</li>
					{/each}
				</ul>
			{:else}
				<p class="ready">Everything the message needs is in place.</p>
			{/if}
			<div class="buttons">
				<button class="btn" type="button" onclick={() => (exporting = false)}>Close</button>
				<button
					class="btn primary"
					type="button"
					disabled={!exportFindings || exportFindings.length > 0}
					onclick={writeExport}
				>
					Save XML…
				</button>
			</div>
		</div>
	</div>
{/if}

<div class="toasts" role="status" aria-live="polite">
	{#each toasts as t (t.id)}
		<div class="toast {t.kind}">{t.text}</div>
	{/each}
</div>

<style>
	.app {
		display: grid;
		grid-template-columns: 340px 1fr;
		grid-template-rows: auto 1fr;
		height: 100vh;
	}
	.bar {
		grid-column: 1 / -1;
		display: flex;
		align-items: center;
		gap: var(--space-3);
		padding: var(--space-2) var(--space-4);
		border-bottom: var(--border-width) solid var(--line);
		background: var(--surface);
	}
	.brand {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		font-weight: var(--weight-heading);
		font-size: var(--step-1);
	}
	.mark {
		width: 22px;
		height: 22px;
		background: var(--accent);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		box-shadow: 2px 2px 0 0 var(--line);
	}
	.search {
		flex: 1;
		min-width: 6rem;
	}
	.modes {
		display: flex;
		flex-shrink: 0;
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		overflow: hidden;
	}
	.modes button {
		font: inherit;
		font-weight: var(--weight-heading);
		color: var(--text);
		background: var(--surface);
		border: 0;
		padding: 4px var(--space-3);
		cursor: pointer;
		white-space: nowrap;
	}
	.modes button.on {
		background: var(--accent);
		color: var(--on-accent);
	}
	.account {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		font-size: var(--step--1);
		min-width: 0;
		flex-shrink: 1;
	}
	.account .who {
		max-width: 180px;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.account .btn {
		flex-shrink: 0;
	}
	.account .offline {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		padding: 0 var(--space-1);
		font-weight: var(--weight-heading);
	}
	main.full {
		grid-column: 1 / -1;
	}
	.list {
		display: flex;
		flex-direction: column;
		border-right: var(--border-width) solid var(--line);
		min-height: 0;
	}
	.items {
		flex: 1;
		overflow: auto;
		padding: var(--space-2);
		display: grid;
		align-content: start;
		gap: var(--space-2);
	}
	.items:focus-visible {
		outline: var(--focus-width) solid var(--focus-color);
		outline-offset: calc(-1 * var(--focus-offset));
	}
	.item {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		padding: var(--space-2) var(--space-3);
		cursor: default;
	}
	.item.sel {
		background: var(--accent);
		color: var(--on-accent);
		box-shadow: var(--shadow);
	}
	.line1 {
		display: flex;
		justify-content: space-between;
		gap: var(--space-2);
	}
	.line2 {
		font-size: var(--step--1);
	}
	.line3 {
		display: flex;
		justify-content: space-between;
		font-size: var(--step--1);
		opacity: 0.8;
	}
	.pill {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		padding: 0 6px;
		color: #000;
		align-self: start;
	}
	.pill.bad {
		background: var(--danger-fill);
	}
	.pill.ok {
		background: var(--ok-fill);
	}
	.none {
		padding: var(--space-4);
		color: var(--muted);
	}
	.foot {
		padding: var(--space-2) var(--space-3);
		font-size: var(--step--1);
		color: var(--muted);
		border-top: var(--border-width) solid var(--line);
	}
	main {
		overflow: auto;
		min-width: 0;
	}
	.welcome {
		padding: var(--space-8) var(--space-6);
		max-width: var(--measure);
	}
	.welcome h1 {
		font-size: var(--step-5);
		line-height: var(--leading-tight);
	}
	.keys {
		list-style: none;
		padding: 0;
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-3);
	}
	.mono {
		font-family: var(--font-mono);
	}
	kbd {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		opacity: 0.75;
	}
	.drop {
		position: fixed;
		inset: var(--space-4);
		border: 4px dashed var(--line);
		border-radius: var(--radius);
		background: color-mix(in srgb, var(--accent) 70%, transparent);
		display: grid;
		place-items: center;
		font-size: var(--step-3);
		font-weight: var(--weight-heading);
		color: #000;
		pointer-events: none;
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
		width: min(520px, 100%);
		max-height: 85vh;
		overflow: auto;
		display: grid;
		gap: var(--space-3);
	}
	.dialog-form {
		display: grid;
		gap: var(--space-3);
	}
	.dialog.wide {
		width: min(680px, 100%);
	}
	.dialog h2 {
		margin: 0;
		font-size: var(--step-2);
	}
	.dialog h3 {
		margin: 0;
		font-size: var(--step-0);
	}
	.dialog p {
		margin: 0;
	}
	.dialog label {
		display: grid;
		gap: var(--space-1);
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
	}
	.note {
		color: var(--muted);
		font-size: var(--step--1);
	}
	.ready {
		font-weight: var(--weight-heading);
		color: var(--ok);
	}
	.rels,
	.issues {
		margin: 0;
		padding-left: var(--space-4);
		font-size: var(--step--1);
		max-height: 240px;
		overflow: auto;
	}
	.issues .error {
		color: var(--danger);
	}
	.issues .warning {
		color: var(--warn);
	}
	.buttons {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-2);
	}
	.toasts {
		position: fixed;
		right: var(--space-4);
		bottom: var(--space-4);
		display: grid;
		gap: var(--space-2);
		max-width: 420px;
	}
	.toast {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		box-shadow: var(--shadow);
		padding: var(--space-2) var(--space-3);
		color: #000;
		background: var(--ok-fill);
	}
	.toast.error {
		background: var(--danger-fill);
	}
</style>
