<script lang="ts">
	// Checks for a new LabelKit release at launch and every six hours (decision 0069). A found
	// update downloads in the background; the banner offers to restart into it.
	import { relaunch } from '@tauri-apps/plugin-process';
	import { check, type Update } from '@tauri-apps/plugin-updater';
	import { onMount } from 'svelte';

	let ready = $state<Update | null>(null);
	let installing = $state(false);
	let problem = $state('');

	async function look() {
		if (ready) return;
		try {
			const update = await check();
			if (!update) return;
			await update.download();
			ready = update;
		} catch {
			// Offline, no release yet, or updates not configured in this build: try again later.
		}
	}

	onMount(() => {
		look();
		const timer = setInterval(look, 6 * 60 * 60 * 1000);
		return () => clearInterval(timer);
	});

	async function restart() {
		if (!ready) return;
		installing = true;
		problem = '';
		try {
			await ready.install();
			await relaunch();
		} catch (e) {
			problem = `The update couldn't be installed: ${e}`;
			installing = false;
		}
	}
</script>

{#if ready}
	<div class="update" role="status">
		<span>LabelKit {ready.version} is ready.</span>
		<button class="btn small primary" type="button" disabled={installing} onclick={restart}>
			{installing ? 'Restarting…' : 'Restart to update'}
		</button>
		{#if problem}<span class="problem">{problem}</span>{/if}
	</div>
{/if}

<style>
	.update {
		position: fixed;
		left: 50%;
		bottom: var(--space-4);
		transform: translateX(-50%);
		display: flex;
		align-items: center;
		gap: var(--space-3);
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		box-shadow: var(--shadow);
		padding: var(--space-2) var(--space-3);
		z-index: 50;
	}
	.problem {
		color: var(--danger);
	}
</style>
