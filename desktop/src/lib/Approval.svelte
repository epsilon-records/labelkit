<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	import { onMount, type Snippet } from 'svelte';
	import { type Split } from './api';

	type Terms = {
		owner: string;
		version: number;
		payee: string;
		payee_id: string;
		start: string;
		until: string;
		currency: string;
		territory: string;
		digest: string;
		pdf: string;
		before: Split[];
		after: Split[];
	};
	let {
		label,
		release,
		version,
		disabled,
		children
	}: {
		label: string;
		release: string;
		version: { preview: { digest: string }; signatures: { pdf_digest: string }[] };
		disabled: boolean;
		children: Snippet;
	} = $props();
	let history = $state<Terms[]>([]);
	let choices = $state<{ id: string; name: string }[]>([]);
	let payee = $state('');
	let start = $state('');
	let consent = $state(false);
	let busy = $state(false);
	let error = $state('');
	let review = $state<Terms | null>(null);
	let token = '';
	let closed = false;
	const date = (v: string) => v.split('-').reverse().join('-');
	const percent = (ppm: number) => (ppm / 10000).toFixed(4).replace(/\.?0+$/, '') + '%';
	function cancel() {
		if (token) void invoke('approval_cancel', { token }).catch(() => {});
		token = '';
		review = null;
		consent = false;
	}
	async function run(action: 'load' | 'review' | 'confirm') {
		if (busy) return;
		busy = true;
		error = '';
		try {
			const scope = { label, release };
			if (action === 'load') {
				payee = '';
				history = await invoke<Terms[]>('approval_history', scope);
				choices = (await invoke<[string, string][]>('approval_payees', scope)).map(
					([id, name]) => ({ id, name })
				);
			} else if (action === 'review') {
				const [key, result] = await invoke<[string, Terms]>('approval_review', {
					...scope,
					digest: version.preview.digest,
					payee,
					start
				});
				token = key;
				if (closed || result.pdf !== version.signatures.at(-1)?.pdf_digest)
					throw new Error('Signature history changed. Reopen this release.');
				review = result;
			} else if (review && consent) {
				await invoke('approval_confirm', { token, consent });
				history = [...history, review];
				token = '';
				cancel();
			}
		} catch (e) {
			cancel();
			error = String(e);
		} finally {
			busy = false;
		}
	}
	onMount(() => {
		void run('load');
		return () => {
			closed = true;
			cancel();
		};
	});
</script>

{#snippet shares(list: Split[])}
	<ul>
		{#each list as s (s.payee_id)}<li>{s.payee} · {percent(s.share_ppm)}</li>{/each}
		<li>Label · {percent(1000000 - list.reduce((n, s) => n + s.share_ppm, 0))}</li>
	</ul>
{/snippet}
{#snippet terms(r: Terms)}
	<p>
		Version {r.version} · {r.payee} ({r.payee_id}) · owner {r.owner}<br />
		{date(r.start)} up to but excluding {date(r.until)} · {r.currency} · {r.territory} · zero advance<br
		/>
		Content SHA-256 · {r.digest}<br />Verified PDF SHA-256 · {r.pdf}
	</p>
	<strong>Before</strong>{@render shares(r.before)}
	<strong>After · share of net receipts</strong>{@render shares(r.after)}
{/snippet}

<h4>Royalty approvals</h4>
{#each history as r (r.digest)}
	<details>
		<summary>Approved v{r.version} · {r.payee} · from {date(r.start)}</summary>{@render terms(r)}
	</details>
{/each}
{#if version.signatures.length && !history.some((r) => r.digest === version.preview.digest)}
	<fieldset disabled={busy || disabled}>
		{#if review}
			{@render children()}
			{@render terms(review)}
			<p>
				This replaces only this payee’s share during the term. Manual shares apply outside it.
				Issued statements stay unchanged. Approval is permanent and books no advance.
			</p>
			<label>
				<input type="checkbox" bind:checked={consent} /> I verified the payee, signatures, dates and net
				rate against the signed agreement.
			</label>
			<button class="btn" type="button" disabled={!consent} onclick={() => run('confirm')}>
				Approve for future statements
			</button>
			<button class="btn" type="button" onclick={cancel}>Cancel</button>
		{:else}
			<label>
				Existing payee<select bind:value={payee}>
					<option value="">
						Choose independently of signer names
					</option>{#each choices as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
				</select>
			</label>
			<button type="button" class="btn" onclick={() => run('load')}>Refresh payees</button>
			<label>Term begins<input type="date" bind:value={start} /></label>
			<button class="btn" type="button" disabled={!payee || !start} onclick={() => run('review')}>
				Review royalty changes
			</button>
		{/if}
	</fieldset>
{/if}
{#if error}<p role="alert">{error}</p>{/if}

<style>
	fieldset {
		display: grid;
		gap: var(--space-2);
		min-width: 0;
	}
	p,
	li {
		overflow-wrap: anywhere;
	}
	button {
		justify-self: start;
	}
</style>
