<script lang="ts">
	import { page } from '$app/state';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	const roleLabel: Record<string, string> = {
		owner: 'Owner',
		catalog_manager: 'Catalog manager',
		rights_admin: 'Rights admin',
		viewer: 'Viewer'
	};

	const tips = $derived(
		data.role === 'catalog_manager'
			? [
					'Import a DDEX ERN file or a SymphonicMS inventory export.',
					'Review your recordings after import.'
				]
			: data.role === 'rights_admin'
				? ['Review agreements and shares under Rights.', 'Browse the releases in your catalogue.']
				: ['Browse releases in your catalogue.', 'Explore the artists on your records.']
	);
</script>

<div class="container">
	<section class="stack" style="max-width: 640px">
		<div class="eyebrow"><span>{data.orgName}</span></div>
		<h1 class="title">Welcome to {page.data.brand?.name ?? 'LabelKit'}</h1>
		<p class="muted" style="margin: 0">
			You're signed in to <strong>{data.orgName}</strong> as {roleLabel[data.role] ?? data.role}.
		</p>
	</section>

	<form method="POST" class="stack" style="max-width: 640px">
		<input type="hidden" name="orgId" value={data.orgId} />
		{#if data.role === 'owner'}
			<h2 class="h2">Set up your label</h2>
			<ol class="stack">
				<li>
					<strong>Brand your portal</strong>
					<p class="soft">Preview your display name, colour and logo before saving.</p>
					<a class="btn primary" href="/org/branding">Review branding</a>
				</li>
				<li>
					<strong>Import your catalogue</strong>
					<p class="soft">
						Start with a dry run of a DDEX ERN file, a ZIP of messages or a SymphonicMS inventory
						CSV. Review changes before applying them.
					</p>
					<button class="btn" name="next" value="import">Go straight to import</button>
				</li>
			</ol>
			<div><button class="btn">Finish setup for now</button></div>
		{:else}
			<h2 class="h2">Start here</h2>
			<ul class="stack">
				{#each tips as tip (tip)}<li>{tip}</li>{/each}
			</ul>
			<div><button class="btn primary">Got it, take me in</button></div>
		{/if}
	</form>
</div>

<style>
	.container {
		overflow-wrap: anywhere;
	}
	ol,
	ul {
		padding-inline-start: 1.5rem;
	}
	ol {
		list-style: decimal;
	}
	ul {
		list-style: disc;
	}
	.btn {
		max-width: 100%;
		white-space: normal;
		height: auto;
	}
</style>
