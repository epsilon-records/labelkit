<script lang="ts">
	import { onDestroy } from 'svelte';
	import Approval from './Approval.svelte';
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
		snapshot: {
			label: string;
			title: string;
			artist: string | null;
			catalog_number: string | null;
			upc: string;
			input: Input;
			lines: { heading: number; text: string }[];
		};
	};
	type Signature = {
		declared_name: string;
		account: string;
		device: string;
		signed_at: string;
		content_digest: string;
		pdf_digest: string;
	};
	type Version = { preview: Preview; author: string; saved_at: string; signatures: Signature[] };
	type Review = {
		token: string;
		version: Version;
		declared_name: string;
		account: string;
		device: string;
	};
	let review = $state<Review | null>(null);
	let name = $state('');
	let consent = $state(false);
	let notice = $state('');
	let dirty = $state(false);
	let closed = false;
	onDestroy(() => {
		closed = true;
		if (review) void invoke('contract_cancel', { token: review.token }).catch(() => {});
	});

	async function signing(
		action: 'review' | 'cancel' | 'sign' | 'export' | 'verify',
		digest: string,
		file?: File
	) {
		if (busy || !versions) return;
		busy = true;
		error = notice = '';
		const scope = { label, release, digest };
		try {
			if (action === 'review') {
				consent = false;
				const result = await invoke<Review>('contract_review', { ...scope, name });
				if (closed) await invoke('contract_cancel', { token: result.token });
				else review = result;
			} else if (action === 'export') {
				const path = await invoke<string | null>('contract_export', scope);
				if (path) notice = 'Saved PDF to ' + path;
			} else if (action === 'verify' && file) {
				if (file.size > 32 * 1024 * 1024) throw new Error('Choose a PDF up to 32 MiB.');
				const ok = await invoke<boolean>('contract_verify', {
					...scope,
					file: Array.from(new Uint8Array(await file.arrayBuffer()))
				});
				notice =
					file.name +
					' · ' +
					digest.slice(0, 12) +
					(ok
						? ' · Exact match with the archived PDF in this catalogue.'
						: ' · Does not match the archived PDF in this catalogue.');
			} else if (review) {
				const token = review.token;
				if (action === 'sign' && consent) {
					const signed = await invoke<Version>('contract_sign', { token, consent });
					versions = [signed, ...versions.slice(1)];
					notice = 'Signature recorded for version ' + signed.preview.version + '.';
				} else await invoke('contract_cancel', { token });
				review = null;
				name = '';
				consent = false;
			}
		} catch (e) {
			error = String(e);
			if (action === 'export' || action === 'verify') {
				// Keep unsaved input on file errors, but close the editor if access changed.
				try {
					await invoke('contract_history', { label, release });
					return;
				} catch (accessError) {
					error = String(accessError);
				}
			}
			review = null;
			consent = false;
			name = '';
			versions = null;
			preview = null;
		} finally {
			busy = false;
		}
	}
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
		error = notice = '';
		const scope = { label, release };
		try {
			if (action === 'open') {
				versions = await invoke<Version[]>('contract_history', scope);
				dirty = false;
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
				dirty = false;
				name = '';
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
		<strong>Contract v{p.version}</strong>
		<div>Label · {p.snapshot.label}</div>
		<div>Title · {p.snapshot.title}</div>
		<div>UPC · {p.snapshot.upc}</div>
		<div>Artist · {p.snapshot.artist ?? ''}</div>
		<div>Catalogue number · {p.snapshot.catalog_number ?? ''}</div>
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

{#snippet audit(s: Signature)}
	<p>
		{s.declared_name} · self-declared · consent recorded {new Date(s.signed_at).toLocaleString(
			'en-GB',
			{ hour12: false }
		)}<br />
		Owner account · {s.account}<br />Installation · {s.device}<br />Content SHA-256 · {s.content_digest}<br
		/>PDF SHA-256 · {s.pdf_digest}
	</p>
{/snippet}
<h3>Contracts</h3>
{#if notice}<p role="status">{notice}</p>{/if}
{#if versions === null}
	<button type="button" class="btn" disabled={busy} onclick={() => run('open')}>
		Open owner drafts
	</button>
{:else if review}
	<h4>In-person review for {review.declared_name}</h4>
	<p>The signer's name is self-declared. Only the owner account is authenticated.</p>
	<p>Owner account · {review.account}<br />Installation · {review.device}</p>
	{@render documentView(review.version.preview)}
	<p>Content SHA-256 · {review.version.preview.digest}</p>
	{#each review.version.signatures as s (s.pdf_digest)}
		{@render audit(s)}
	{/each}
	<fieldset disabled={busy}>
		<label>
			<span>
				<input type="checkbox" bind:checked={consent} /> I have reviewed version {review.version
					.preview.version} and choose to sign it electronically as {review.declared_name}.
			</span>
		</label>
		<button type="button" class="btn" disabled={!consent} onclick={() => signing('sign', '')}>
			Sign version {review.version.preview.version}
		</button>
		<button type="button" class="btn" onclick={() => signing('cancel', '')}>
			Cancel without signing
		</button>
	</fieldset>
{:else}
	<p>Contracts stay on this computer. Only separately approved terms affect future statements.</p>
	<fieldset
		disabled={busy}
		oninput={() => {
			preview = null;
			dirty = true;
			name = '';
			notice = '';
		}}
	>
		<label>
			Supplied Markdown template
			<small>
				For an amendment include a separate line in the signed template using the prior content hash
				and effective date. Use the format “Supersedes SHA-256 HASH from YYYY-MM-DD”.
			</small><textarea rows="6" bind:value={input.template}></textarea>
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
	{#if versions.length && !dirty}
		<fieldset disabled={busy}>
			<h4>Sign saved version {versions[0].preview.version} in person</h4>
			<p>
				Hand the Mac to each signer in turn. Each person enters their own name and reviews the saved
				version.
			</p>
			<label>Declared signer name<input autocomplete="off" bind:value={name} /></label>
			<button
				type="button"
				class="btn"
				disabled={!name.trim()}
				onclick={() => signing('review', versions?.[0].preview.digest ?? '')}
			>
				Review before signing
			</button>
		</fieldset>
	{:else if dirty}
		<p>Preview and save your changes before signing.</p>
	{/if}
	{#if versions.length && !dirty}
		{#key versions[0]}<Approval {label} {release} version={versions[0]} disabled={busy}>
				{@render documentView(versions[0].preview)}
			</Approval>{/key}
	{/if}
	{#each versions as v (v.preview.version)}
		<details>
			<summary>
				Version {v.preview.version} · {v.signatures.length} signatures · {new Date(
					v.saved_at
				).toLocaleString('en-GB', {
					hour12: false
				})} · {v.author}
			</summary>
			{@render documentView(v.preview)}
			{#each v.signatures as s, index (s.pdf_digest)}
				<fieldset disabled={busy}>
					<strong>PDF through signature {index + 1}</strong>
					{@render audit(s)}
					<button class="btn" type="button" onclick={() => signing('export', s.pdf_digest)}>
						Export PDF to a new file
					</button>
					<small>
						Verification compares every byte with the PDF stored in this local catalogue. It does
						not confirm the signer’s identity.
					</small>
					<label>
						Verify this export<input
							type="file"
							accept=".pdf"
							onchange={(e) => {
								const file = e.currentTarget.files?.[0];
								e.currentTarget.value = '';
								if (file) void signing('verify', s.pdf_digest, file);
							}}
						/>
					</label>
				</fieldset>
			{/each}
			<details>
				<summary>Saved template</summary>
				<pre>{v.preview.snapshot.input.template}</pre>
			</details>
		</details>
	{/each}
{/if}
{#if error}<p role="alert">{error}</p>{/if}

<style>
	p {
		overflow-wrap: anywhere;
	}
	input[type='checkbox'] {
		width: auto;
	}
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
