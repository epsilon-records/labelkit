<script lang="ts">
	// One editable catalogue field. Enter or leaving the field saves; Escape puts the old value back.
	type Props = {
		label: string;
		value: string | null;
		path: string;
		kind?: 'text' | 'select' | 'date' | 'year' | 'clock';
		/** A select's choices: the stored value, or the value with the words shown for it. */
		options?: (string | { value: string; label: string })[];
		mono?: boolean;
		disabled?: boolean;
		placeholder?: string;
		hint?: string;
		missing?: boolean;
		onsave: (value: string | null) => Promise<unknown>;
	};
	let {
		label,
		value,
		path,
		kind = 'text',
		options = [],
		mono = false,
		disabled = false,
		placeholder = '',
		hint = '',
		missing = false,
		onsave
	}: Props = $props();

	let draft = $state('');
	let error = $state('');
	let saving = $state(false);
	const id = $derived(`f-${path.replace(/[^a-z0-9]/gi, '-')}`);

	// Dates show and are typed day first (15-01-2027); the catalogue stores ISO (2027-01-15).
	const shown = (v: string | null) =>
		kind === 'date' && v && /^\d{4}-\d{2}-\d{2}$/.test(v)
			? v.split('-').reverse().join('-')
			: (v ?? '');
	const stored = (v: string) => {
		const m = /^(\d{1,2})[-./](\d{1,2})[-./](\d{4})$/.exec(v);
		return kind === 'date' && m ? `${m[3]}-${m[2].padStart(2, '0')}-${m[1].padStart(2, '0')}` : v;
	};

	$effect(() => {
		// The same component can move to another record's field: drop what was typed for the last one.
		void path;
		draft = shown(value);
		error = '';
	});

	async function save() {
		const next = stored(draft.trim());
		if (next === (value ?? '')) return;
		saving = true;
		try {
			await onsave(next === '' ? null : next);
			error = '';
		} catch (e) {
			error = String(e);
		} finally {
			saving = false;
		}
	}

	function keydown(event: KeyboardEvent) {
		if (event.key === 'Enter' && kind !== 'select') {
			event.preventDefault();
			(event.currentTarget as HTMLElement).blur();
		} else if (event.key === 'Escape') {
			draft = shown(value);
			error = '';
			(event.currentTarget as HTMLElement).blur();
		}
	}
</script>

<div class="field" class:missing class:invalid={error} data-path={path}>
	<label for={id}>{label}</label>
	{#if kind === 'select'}
		<select
			{id}
			bind:value={draft}
			onchange={save}
			onkeydown={keydown}
			{disabled}
			aria-invalid={!!error}
		>
			<option value="">—</option>
			{#each options as option (typeof option === 'string' ? option : option.value)}
				{@const o = typeof option === 'string' ? { value: option, label: option } : option}
				<option value={o.value}>{o.label}</option>
			{/each}
		</select>
	{:else}
		<input
			{id}
			class:mono
			bind:value={draft}
			onblur={save}
			onkeydown={keydown}
			{disabled}
			placeholder={placeholder ||
				(kind === 'date'
					? 'DD-MM-YYYY'
					: kind === 'year'
						? 'YYYY'
						: kind === 'clock'
							? 'm:ss'
							: '')}
			inputmode={kind === 'year' ? 'numeric' : undefined}
			spellcheck="false"
			autocomplete="off"
			aria-invalid={!!error}
			aria-describedby={error ? `${id}-error` : undefined}
		/>
	{/if}
	{#if error}
		<p class="error" id="{id}-error" role="alert">{error}</p>
	{:else if hint}
		<p class="hint">{hint}</p>
	{/if}
	{#if saving}<span class="saving" aria-hidden="true"></span>{/if}
</div>

<style>
	.field {
		display: grid;
		gap: var(--space-1);
		position: relative;
		min-width: 0;
	}
	label {
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
		color: var(--muted);
	}
	.missing label::after {
		content: ' · missing';
		color: var(--danger);
	}
	input,
	select {
		font: inherit;
		font-weight: var(--weight-base);
		color: var(--text);
		background: var(--surface);
		border: var(--border-width) solid var(--line-control);
		border-radius: var(--radius-sm);
		padding: 6px var(--space-2);
		min-width: 0;
		width: 100%;
	}
	input.mono {
		font-family: var(--font-mono);
	}
	.missing input,
	.missing select {
		background: color-mix(in srgb, var(--danger-fill) 14%, var(--surface));
	}
	.invalid input,
	.invalid select {
		border-color: var(--danger);
	}
	input:focus-visible,
	select:focus-visible {
		outline: var(--focus-width) solid var(--focus-color);
		outline-offset: var(--focus-offset);
	}
	input:disabled,
	select:disabled {
		opacity: 0.7;
	}
	.error,
	.hint {
		margin: 0;
		font-size: var(--step--1);
	}
	.error {
		color: var(--danger);
	}
	.hint {
		color: var(--muted);
	}
	.saving {
		position: absolute;
		right: var(--space-2);
		top: calc(var(--step--1) * 1.5 + 14px);
		width: 8px;
		height: 8px;
		background: var(--accent);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-pill);
	}
</style>
