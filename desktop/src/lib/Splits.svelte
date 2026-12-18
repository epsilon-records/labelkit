<script lang="ts">
	// Who earns what share of this release's net receipts. What's left stays with the label.
	import { percent, royalties, type Split } from './api';

	type Props = { releaseId: string; onerror: (m: string) => void };
	let { releaseId, onerror }: Props = $props();
	let splits = $state<Split[]>([]);
	// The release the shown splits belong to; a reply for an earlier release is dropped.
	let splitsFor = $state<string | null>(null);
	let payee = $state('');
	let share = $state('');

	async function load(id: string) {
		try {
			const list = await royalties.splits(id);
			if (id === releaseId) {
				splits = list;
				splitsFor = id;
			}
		} catch (e) {
			if (id === releaseId) onerror(String(e));
		}
	}
	$effect(() => {
		const id = releaseId;
		splits = [];
		splitsFor = null;
		load(id);
	});
	const shown = $derived(splitsFor === releaseId ? splits : []);
	const total = $derived(shown.reduce((a, s) => a + s.share_ppm, 0));

	async function add(event: SubmitEvent) {
		event.preventDefault();
		try {
			const id = releaseId;
			await royalties.setSplit(id, payee, share);
			payee = '';
			share = '';
			await load(id);
		} catch (e) {
			onerror(String(e));
		}
	}
	async function remove(release: string, payeeId: string) {
		if (release !== releaseId) return;
		try {
			await royalties.removeSplit(release, payeeId);
			await load(release);
		} catch (e) {
			onerror(String(e));
		}
	}
</script>

<div class="splits" data-path="release.splits">
	<small>
		Manual shares apply unless an approved contract overrides a payee’s rate for the report period.
	</small>
	<ul>
		{#each shown as s (s.payee_id)}
			<li>
				<span>{s.payee}</span><span class="mono">{percent(s.share_ppm)}</span>
				<button
					type="button"
					class="x"
					aria-label="Remove {s.payee}'s share"
					onclick={() => remove(splitsFor ?? '', s.payee_id)}
				>
					×
				</button>
			</li>
		{:else}
			<li class="empty">No manual shares.</li>
		{/each}
		{#if shown.length}<li class="label">
				Manual label share <span class="mono">{percent(1_000_000 - total)}</span>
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
