<script lang="ts">
	import { api, type CreditRow } from './api';

	type Props = {
		ownerKind: 'release' | 'recording';
		ownerId: string;
		credits: CreditRow[];
		roles: string[];
		path: string;
		disabled?: boolean;
		missing?: boolean;
		onchange: () => void;
		onerror: (message: string) => void;
	};
	let { ownerKind, ownerId, credits, roles, path, disabled, missing, onchange, onerror }: Props =
		$props();

	let name = $state('');
	let role = $state('main');
	const allowed = $derived(
		ownerKind === 'release' ? roles.filter((r) => r === 'main' || r === 'featured') : roles
	);

	async function add(event: SubmitEvent) {
		event.preventDefault();
		if (!name.trim()) return;
		try {
			await api.addCredit(ownerKind, ownerId, name, role);
			name = '';
			onchange();
		} catch (e) {
			onerror(String(e));
		}
	}

	async function remove(id: string) {
		try {
			await api.removeCredit(id);
			onchange();
		} catch (e) {
			onerror(String(e));
		}
	}
</script>

<div class="credits" class:missing data-path={path}>
	<ul>
		{#each credits as credit (credit.id)}
			<li>
				<span class="name">{credit.name}</span>
				<span class="role">{credit.role}</span>
				{#if !disabled}
					<button
						type="button"
						class="x"
						aria-label="Remove {credit.name} as {credit.role}"
						onclick={() => remove(credit.id)}
					>
						×
					</button>
				{/if}
			</li>
		{:else}
			<li class="empty">No artists yet</li>
		{/each}
	</ul>
	{#if !disabled}
		<form onsubmit={add}>
			<input
				bind:value={name}
				placeholder="Artist name"
				aria-label="Artist name"
				autocomplete="off"
				spellcheck="false"
			/>
			<select bind:value={role} aria-label="Role">
				{#each allowed as r (r)}
					<option value={r}>{r}</option>
				{/each}
			</select>
			<button type="submit" class="btn">Add</button>
		</form>
	{/if}
</div>

<style>
	.credits {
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
		align-items: center;
		gap: var(--space-2);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		background: var(--surface);
		padding: 2px var(--space-2);
	}
	li.empty {
		border-style: dashed;
		color: var(--muted);
	}
	.missing li.empty {
		background: color-mix(in srgb, var(--danger-fill) 14%, var(--surface));
	}
	.role {
		font-family: var(--font-mono);
		font-size: var(--step--1);
		background: var(--accent-soft);
		color: var(--on-accent);
		border-radius: var(--radius-sm);
		padding: 0 var(--space-1);
	}
	.x {
		font: inherit;
		border: 0;
		background: none;
		color: var(--text);
		cursor: pointer;
		padding: 0 2px;
	}
	form {
		display: flex;
		gap: var(--space-2);
	}
	input,
	select {
		font: inherit;
		color: var(--text);
		background: var(--surface);
		border: var(--border-width) solid var(--line-control);
		border-radius: var(--radius-sm);
		padding: 4px var(--space-2);
		min-width: 0;
	}
	input {
		flex: 1;
	}
	:focus-visible {
		outline: var(--focus-width) solid var(--focus-color);
		outline-offset: var(--focus-offset);
	}
</style>
