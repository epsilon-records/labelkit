<script lang="ts">
	// Who earns what share of this release's net receipts. What's left stays with the label.
	import { percent, royalties, type Split } from './api';

	type Props = { releaseId: string; onerror: (m: string) => void };
	let { releaseId, onerror }: Props = $props();
	let splits = $state<Split[]>([]);
	let payee = $state('');
	let share = $state('');

	async function load() {
		try {
			splits = await royalties.splits(releaseId);
		} catch (e) {
			onerror(String(e));
		}
	}
	$effect(() => {
		void releaseId;
		load();
	});
	const total = $derived(splits.reduce((a, s) => a + s.share_ppm, 0));

	async function add(event: SubmitEvent) {
		event.preventDefault();
		try {
			await royalties.setSplit(releaseId, payee, share);
			payee = '';
			share = '';
			await load();
		} catch (e) {
			onerror(String(e));
		}
	}
	async function remove(id: string) {
		try {
			await royalties.removeSplit(releaseId, id);
			await load();
		} catch (e) {
			onerror(String(e));
		}
	}
</script>

<div class="splits" data-path="release.splits">
	<ul>
		{#each splits as s (s.payee_id)}
			<li>
				<span>{s.payee}</span><span class="mono">{percent(s.share_ppm)}</span>
				<button
					type="button"
					class="x"
					aria-label="Remove {s.payee}'s share"
					onclick={() => remove(s.payee_id)}
				>
					×
				</button>
			</li>
		{:else}
			<li class="empty">No splits: the label keeps all net receipts.</li>
		{/each}
		{#if splits.length}<li class="label">
				Label keeps <span class="mono">{percent(1_000_000 - total)}</span>
			</li>{/if}
	</ul>
	<form onsubmit={add}>
		<input bind:value={payee} placeholder="Payee name" aria-label="Payee" autocomplete="off" />
		<input bind:value={share} placeholder="50%" aria-label="Share" class="mono" />
		<button class="btn" type="submit">Set share</button>
	</form>
</div>

<style>
	.splits {
		display: grid;
		gap: var(--space-2);
	}
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
	li {
		display: inline-flex;
		gap: var(--space-2);
		align-items: center;
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		background: var(--surface);
		padding: 2px var(--space-2);
	}
	li.empty,
	li.label {
		border-style: dashed;
		color: var(--muted);
	}
	.mono {
		font-family: var(--font-mono);
	}
	.x {
		font: inherit;
		border: 0;
		background: none;
		color: var(--text);
		cursor: pointer;
	}
	form {
		display: flex;
		gap: var(--space-2);
	}
	form input {
		flex: 1;
	}
	form input.mono {
		flex: 0 0 90px;
	}
</style>
