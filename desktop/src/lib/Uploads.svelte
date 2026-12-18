<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	import { promote, type LabelRef, type ReleaseDetail } from './api';
	import { active, type Transfer } from './uploads';

	let {
		detail,
		rows,
		onerror,
		refresh
	}: {
		detail: ReleaseDetail;
		rows: Transfer[];
		onerror: (msg: string) => void;
		refresh: () => Promise<void>;
	} = $props();
	let labels = $state<LabelRef[]>([]);
	let org = $state('');
	let busy = $state(false);
	let files = $derived(
		detail.assets.filter((a) => a.format && ['WAV', 'JPEG', 'PNG'].includes(a.format))
	);
	const messages: Record<string, string> = {
		ready: 'Verified',
		rejected: 'Verification failed. Check the file and upload again.',
		changed: 'File changed or missing. Cancel and attach it again.',
		expired: 'Expired. Upload again.',
		denied: 'Check label access.',
		invalid: 'Check this attachment.',
		full: 'Label limit reached. Waiting for a slot.',
		retrying: 'Connection interrupted. Retrying…',
		cancelled: 'Cancelled',
		cancelling: 'Cancelling…',
		queued: 'Queued',
		uploading: 'Uploading',
		verifying: 'Verifying…'
	};
	async function choose() {
		busy = true;
		try {
			labels = (await promote.labels()).filter((l) =>
				['owner', 'catalog_manager'].includes(l.role)
			);
			if (!labels.length) onerror('You need a label with catalogue access.');
		} catch (e) {
			onerror(String(e));
		} finally {
			busy = false;
		}
	}
	async function upload() {
		busy = true;
		try {
			await invoke('upload_release', {
				release: detail.release.id,
				org,
				assets: files.map((a) => a.id)
			});
			await refresh();
		} catch (e) {
			onerror(String(e));
		} finally {
			busy = false;
		}
	}
	async function cancel(id: string) {
		try {
			await invoke('upload_cancel', { id });
			await refresh();
		} catch (e) {
			onerror(String(e));
		}
	}
</script>

{#if files.length || rows.length}
	<section aria-label="File uploads">
		{#if files.length}
			{#if labels.length}
				<select aria-label="Upload to label" bind:value={org} disabled={busy}>
					<option value="">Choose destination label</option>
					{#each labels as label (label.org_id)}<option value={label.org_id}>
							{label.name} · {label.org_id.slice(-8)}
						</option>{/each}
				</select>
				<button class="btn small" disabled={!org || busy} onclick={upload}>
					{busy ? 'Checking files…' : `Upload ${files.length} file(s)`}
				</button>
			{:else}
				<button class="btn small" disabled={busy} onclick={choose}>
					Upload masters and cover…
				</button>
			{/if}
		{/if}
		{#each rows.filter((r) => r.release === detail.release.id || active(r) || r.status === 'changed') as row (row.id)}
			<p>
				{row.title} · {row.name} → {labels.find((l) => l.org_id === row.org)?.name ??
					row.org.slice(-8)} · {messages[row.status]} ({row.done}/{row.total})
				{#if (active(row) || row.status === 'changed') && row.status !== 'cancelling'}<button
						class="btn small"
						onclick={() => cancel(row.id)}
					>
						Cancel
					</button>{/if}
			</p>
		{/each}
	</section>
{/if}

<style>
	section {
		margin-bottom: var(--space-3);
		font-size: var(--step--1);
		overflow-wrap: anywhere;
	}
	p {
		margin: var(--space-1) 0;
	}
</style>
