<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	import { onDestroy } from 'svelte';
	import { percent } from './api';

	let { label, release }: { label: string; release: string } = $props();
	type Sheet = {
		title: string;
		label: string;
		upc: string;
		shares: { payee_id: string; payee: string; share_ppm: number }[];
		remainder: number;
		consent: string;
	};
	type View = {
		sheet: Sheet;
		digest: string;
		addresses: string[];
		history: {
			sheet: Sheet;
			digest: string;
			name: string;
			signed_at: string;
			submitted_at: string | null;
			confirmation_code: string | null;
			owner: string;
			payee_id: string;
		}[];
	};
	type Invitation = { id: string; svg: string; payee: string };
	let view = $state<View>();
	let invitation = $state<Invitation>();
	type Submission = { name: string; digest: string; code: string };
	let pending = $state<Submission>();
	let verified = $state(false);
	let address = $state('');
	let notice = $state('');
	let busy = $state(false);
	let generation = 0;
	let timer: ReturnType<typeof setTimeout>;
	function revoke(id: string) {
		return invoke('sheet_close', { id }).catch(() => {
			notice = 'Close failed. Leave the sheet closed for 15 seconds to expire access.';
		});
	}
	function close() {
		generation++;
		pending = undefined;
		verified = false;
		clearTimeout(timer);
		if (invitation) void revoke(invitation.id);
		invitation = undefined;
		view = undefined;
		busy = false;
		notice = '';
	}
	onDestroy(close);
	async function load(message = '') {
		const epoch = ++generation;
		busy = true;
		notice = message;
		view = undefined;
		try {
			const result = await invoke<View>('sheet_view', { label, release });
			if (epoch !== generation) return;
			view = result;
			address = result.addresses[0] ?? '';
		} catch (e) {
			if (epoch === generation) notice = String(e);
		} finally {
			if (epoch === generation) busy = false;
		}
	}
	function monitor(id: string) {
		timer = setTimeout(async () => {
			try {
				const result = await invoke<Submission | null>('sheet_ping', { id });
				if (invitation?.id !== id || busy) return;
				if (result) {
					if (result.digest !== view?.digest || result.name !== invitation.payee) {
						close();
						notice = 'The submitted sheet did not match. Invitation closed.';
						return;
					}
					pending = result;
				}
				monitor(id);
			} catch {
				if (invitation?.id !== id || busy) return;
				pending = undefined;
				verified = false;
				invitation = undefined;
				await load('Invitation ended. Check the signature history below.');
			}
		}, 3000);
	}
	async function decide(accept: boolean) {
		if (!pending || !invitation || busy || (accept && !verified)) return;
		const id = invitation.id;
		busy = true;
		clearTimeout(timer);
		let message = accept
			? 'Signature confirmed and saved.'
			: 'Submission rejected. No signature saved.';
		try {
			if (accept)
				await invoke('sheet_confirm', { id, digest: pending.digest, code: pending.code, verified });
			else await invoke('sheet_close', { id });
		} catch (e) {
			message = String(e) + ' Check signature history.';
			await revoke(id);
		}
		if (invitation?.id !== id) return;
		pending = undefined;
		verified = false;
		invitation = undefined;
		await load(message);
	}
	async function invite(payee: string) {
		if (!view || busy || invitation) return;
		const epoch = generation;
		busy = true;
		notice = '';
		try {
			const result = await invoke<Invitation>('sheet_open', {
				label,
				release,
				address,
				payee,
				digest: view.digest
			});
			if (epoch !== generation) {
				await revoke(result.id);
				return;
			}
			invitation = {
				...result,
				payee: view.sheet.shares.find((s) => s.payee_id === payee)?.payee ?? ''
			};
			monitor(result.id);
		} catch (e) {
			if (epoch === generation) notice = String(e);
		} finally {
			if (epoch === generation) busy = false;
		}
	}
</script>

{#snippet terms(sheet: Sheet)}
	<strong>{sheet.title} · {sheet.label} · UPC {sheet.upc}</strong>
	{#each sheet.shares as s (s.payee_id)}
		<div>{s.payee} · {percent(s.share_ppm)}</div>
	{/each}
	<div>Label remainder · {percent(sheet.remainder)} · Total 100%</div>
	<small>{sheet.consent}</small>
{/snippet}
<section>
	{#if view || busy}
		<button class="btn" onclick={close}>Close split sheet</button>
	{:else}
		<button class="btn" onclick={() => load()}>Review split sheet</button>
	{/if}
	{#if notice}<p role="status">{notice}</p>{/if}
	{#if view}
		<h3>Manual split sheet</h3>
		{@render terms(view.sheet)}
		<small>SHA-256 · {view.digest}</small>
		<p>
			Use trusted Wi-Fi only. HTTP is unencrypted and names are self-declared. Anyone with the QR
			code can read all shares and submit a name. Verify the signer in person and compare codes and
			terms before saving.
		</p>
		{#if pending}
			<h3>Pending signature from {pending.name}</h3>
			<strong>Compare code · {pending.code}</strong>
			<p>
				Check this code on the signer’s phone. Review the shares and consent above together. Reject
				if anything differs.
			</p>
			<label>
				<input type="checkbox" bind:checked={verified} disabled={busy} /> I verified {pending.name} in
				person and matched the phone code and the exact terms above.
			</label>
			<button class="btn" disabled={!verified || busy} onclick={() => decide(true)}>
				Confirm and save signature
			</button>
			<button class="btn" disabled={busy} onclick={() => decide(false)}>Reject submission</button>
		{:else if invitation}
			<strong>Invitation for {invitation.payee}</strong>
			<img
				width="300"
				height="300"
				alt="Private invitation QR code"
				src={'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(invitation.svg)}
			/>
			<p>
				Scan on the same Wi-Fi. The code stops working on submission. Confirm within five minutes of
				opening. Closing discards pending signatures.
			</p>
		{:else if !view.sheet.shares.length}
			<p>Set manual shares and reopen this sheet to invite collaborators.</p>
		{:else if !address}
			<p>Join a private IPv4 Wi-Fi network and reopen this sheet.</p>
		{:else}
			<label>
				Wi-Fi address <select bind:value={address} disabled={busy}>
					{#each view.addresses as ip (ip)}<option>{ip}</option>{/each}
				</select>
			</label>
			{#each view.sheet.shares as share (share.payee_id)}
				{#if view.history.some((h) => h.digest === view?.digest && h.payee_id === share.payee_id)}
					<div>{share.payee} signed</div>
				{:else}
					<button class="btn" disabled={busy} onclick={() => invite(share.payee_id)}>
						Open Wi-Fi invitation for {share.payee}
					</button>
				{/if}
			{/each}
		{/if}
		<h3>Signature history</h3>
		{#each view.history as receipt (receipt.digest + receipt.payee_id)}
			<details>
				<summary>
					{receipt.name} · {new Date(receipt.signed_at).toLocaleString('en-GB', { hour12: false })}
				</summary>
				{@render terms(receipt.sheet)}
				{#if receipt.submitted_at}
					<small>
						Submitted {new Date(receipt.submitted_at).toLocaleString('en-GB', { hour12: false })} · Owner
						confirmed code {receipt.confirmation_code}
					</small>
				{:else}
					<small>Earlier receipt without owner confirmation</small>
				{/if}
				<small>Owner · {receipt.owner} · SHA-256 · {receipt.digest}</small>
			</details>
		{:else}
			<small>No signatures recorded.</small>
		{/each}
	{/if}
</section>

<style>
	section,
	details {
		display: grid;
		justify-items: start;
		gap: var(--space-2);
		overflow-wrap: anywhere;
		min-width: 0;
	}
	small {
		display: block;
		color: var(--muted);
	}
	img {
		max-width: 100%;
		height: auto;
	}
</style>
