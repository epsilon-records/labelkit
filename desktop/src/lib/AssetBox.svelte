<script lang="ts">
	// A master or cover slot: what is attached, what the local check measured, and how to replace it.
	import { open } from '@tauri-apps/plugin-dialog';
	import { api, clock, megabytes, type Asset } from './api';

	type Props = {
		kind: 'master' | 'artwork';
		ownerKind: 'release' | 'recording';
		ownerId: string;
		asset: Asset | undefined;
		path: string;
		disabled?: boolean;
		onchange: () => void;
		onerror: (message: string) => void;
	};
	let { kind, ownerKind, ownerId, asset, path, disabled, onchange, onerror }: Props = $props();
	let busy = $state(false);

	const name = $derived(asset ? asset.path.split(/[\\/]/).pop() : '');
	const facts = $derived.by(() => {
		const r = asset?.report;
		if (!r) return [];
		if (kind === 'artwork')
			// Size and format as the catalogue keeps them next to the file; colour from the check.
			return [
				asset?.format,
				asset?.width && asset.height && `${asset.width} × ${asset.height} px`,
				r.color
			].filter(Boolean);
		return [
			r.sample_rate && `${(r.sample_rate / 1000).toFixed(1)} kHz`,
			r.bit_depth && `${r.bit_depth}-bit`,
			r.channels === 2 ? 'stereo' : r.channels && `${r.channels} ch`,
			r.duration_ms != null && clock(r.duration_ms),
			r.integrated_lufs != null && `${r.integrated_lufs} LUFS`,
			r.true_peak_dbtp != null && `${r.true_peak_dbtp} dBTP`
		].filter(Boolean);
	});
	const errors = $derived(asset?.report.findings.filter((f) => f.level === 'error') ?? []);

	async function choose() {
		const picked = await open({
			multiple: false,
			filters:
				kind === 'master'
					? [{ name: 'WAV master', extensions: ['wav', 'wave'] }]
					: [{ name: 'Cover artwork', extensions: ['jpg', 'jpeg', 'png'] }]
		});
		if (typeof picked !== 'string') return;
		busy = true;
		try {
			await api.attachFile(ownerKind, ownerId, picked);
			onchange();
		} catch (e) {
			onerror(String(e));
		} finally {
			busy = false;
		}
	}
</script>

<div
	class="asset"
	class:empty={!asset}
	class:bad={errors.length}
	class:ok={asset && !errors.length}
	data-path={path}
>
	<div class="head">
		<strong>{kind === 'master' ? 'Master' : 'Cover'}</strong>
		{#if asset}
			<span class="badge">{errors.length ? 'Fix' : 'Checked'}</span>
		{/if}
		{#if !disabled}
			<button type="button" class="btn small" onclick={choose} disabled={busy}>
				{busy ? 'Checking…' : asset ? 'Replace…' : 'Choose…'}
			</button>
		{/if}
	</div>
	{#if asset}
		<p class="file" title={asset.path}>{name} · {megabytes(asset.bytes)}</p>
		{#if facts.length}<p class="facts">{facts.join(' · ')}</p>{/if}
		{#if asset.report.findings.length}
			<ul>
				{#each asset.report.findings as finding (finding.code)}
					<li class={finding.level}>{finding.message}</li>
				{/each}
			</ul>
		{/if}
	{:else}
		<p class="drop">
			{kind === 'master'
				? 'Drop the WAV here, or anywhere with this track selected.'
				: 'Drop the JPEG or PNG cover anywhere on this release.'}
		</p>
	{/if}
</div>

<style>
	.asset {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		padding: var(--space-3);
		display: grid;
		gap: var(--space-1);
		min-width: 0;
	}
	.empty {
		border-style: dashed;
		background: color-mix(in srgb, var(--danger-fill) 10%, var(--surface));
	}
	.head {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}
	.head .btn {
		margin-left: auto;
	}
	.badge {
		font-size: var(--step--1);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		padding: 0 var(--space-1);
		color: #000;
	}
	.ok .badge {
		background: var(--ok-fill);
	}
	.bad .badge {
		background: var(--danger-fill);
	}
	p {
		margin: 0;
		font-size: var(--step--1);
	}
	.file,
	.facts {
		font-family: var(--font-mono);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.drop {
		color: var(--muted);
	}
	ul {
		margin: 0;
		padding-left: var(--space-4);
		font-size: var(--step--1);
	}
	li.error {
		color: var(--danger);
	}
	li.warning {
		color: var(--warn);
	}
</style>
