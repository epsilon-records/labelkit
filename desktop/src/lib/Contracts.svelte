<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	let { label, release }: { label: string; release: string } = $props();
	type Input = {
		template: string;
		rate: string;
		advance: string;
		currency: string;
		term_months: number;
		territory: string;
	};
	type Preview = {
		version: number;
		digest: string;
		snapshot: { input: Input; lines: { heading: number; text: string }[] };
	};
	type Version = { preview: Preview; author: string; saved_at: string };
	let input = $state<Input>({
		template: '',
		rate: '',
		advance: '',
		currency: '',
		term_months: 0,
		territory: ''
	});
	let versions = $state<Version[] | null>(null);
	let preview = $state<Preview | null>(null);
	let busy = $state(false);
	let error = $state('');
	const fields = [
		'label',
		'title',
		'upc',
		'artist',
		'catalog_number',
		'rate',
		'advance',
		'currency',
		'term_months',
		'territory'
	]
		.map((k) => '{{' + k + '}}')
		.join(' ');

	async function run(action: 'open' | 'preview' | 'save') {
		if (busy) return;
		busy = true;
		error = '';
		const scope = { label, release };
		try {
			if (action === 'open') {
				versions = await invoke<Version[]>('contract_history', scope);
				if (versions.length) input = { ...versions[0].preview.snapshot.input };
			} else if (action === 'preview') {
				preview = null;
				preview = await invoke<Preview>('contract_preview', {
					...scope,
					input: $state.snapshot(input)
				});
			} else if (preview && versions) {
				const saved = await invoke<Version>('contract_save', {
					...scope,
					input: $state.snapshot(input),
					digest: preview.digest
				});
				versions = [saved, ...versions];
				preview = null;
			}
		} catch (e) {
			error = String(e);
			preview = null;
		} finally {
			busy = false;
		}
	}
</script>

{#snippet documentView(p: Preview)}
	{@const terms = p.snapshot.input}
	<article>
		<strong>Draft v{p.version}</strong>
		<p>
			{terms.rate}% · {terms.advance}
			{terms.currency} · {terms.term_months} months · {terms.territory}
		</p>
		{#each p.snapshot.lines as line, index (index)}
			{#if line.heading}
				<div role="heading" aria-level={line.heading + 3} class="heading">{line.text}</div>
			{:else}
				<div>{line.text}</div>
			{/if}
		{/each}
	</article>
{/snippet}

<h3>Contract drafts</h3>
{#if versions === null}
	<button type="button" class="btn" disabled={busy} onclick={() => run('open')}>
		Open owner drafts
	</button>
{:else}
	<p>Unsigned drafts stay on this computer. They have no effect on statements or payouts.</p>
	<fieldset disabled={busy} oninput={() => (preview = null)}>
		<label>
			Supplied Markdown template<textarea rows="6" bind:value={input.template}></textarea>
		</label>
		<small>Use plain text and #, ## or ### headings. Available fields are {fields}.</small>
		<div class="terms">
			<label>Rate (%)<input inputmode="decimal" bind:value={input.rate} /></label>
			<label>Advance<input inputmode="decimal" bind:value={input.advance} /></label>
			<label>Currency<input maxlength="3" bind:value={input.currency} /></label>
			<label>
				Term (months)<input type="number" min="1" step="1" bind:value={input.term_months} />
			</label>
			<label>
				Territory<input placeholder="Worldwide or country codes" bind:value={input.territory} />
			</label>
		</div>
		<button type="button" class="btn" onclick={() => run('preview')}>Preview draft</button>
		{#if preview}
			{@render documentView(preview)}
			<button type="button" class="btn" onclick={() => run('save')}>
				Save draft v{preview.version}
			</button>
		{/if}
	</fieldset>
	{#each versions as v (v.preview.version)}
		<details>
			<summary>
				Draft v{v.preview.version} · {new Date(v.saved_at).toLocaleString('en-GB', {
					hour12: false
				})} · {v.author}
			</summary>
			{@render documentView(v.preview)}
			<details>
				<summary>Saved template</summary>
				<pre>{v.preview.snapshot.input.template}</pre>
			</details>
		</details>
	{/each}
{/if}
{#if error}<p role="alert">{error}</p>{/if}

<style>
	fieldset,
	label {
		display: grid;
		gap: var(--space-2);
		min-width: 0;
	}
	fieldset {
		padding: 0;
		border: 0;
		margin: var(--space-3) 0;
	}
	.terms {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
		gap: var(--space-2);
	}
	input,
	textarea {
		width: 100%;
		min-width: 0;
	}
	textarea {
		font: inherit;
		color: inherit;
		background: var(--bg);
		padding: var(--space-2);
	}
	button {
		justify-self: start;
	}
	summary {
		cursor: pointer;
		overflow-wrap: anywhere;
	}
	article,
	pre {
		padding: var(--space-3);
		border: 1px solid currentColor;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	article div {
		min-height: 1em;
	}
	.heading {
		font-weight: bold;
		font-size: 1.15em;
	}
</style>
