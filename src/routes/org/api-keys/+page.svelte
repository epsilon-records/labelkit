<script lang="ts">
	import { page } from '$app/state';
	import { Button } from '#lib/components/ui/button/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import * as Field from '#lib/components/ui/field/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import type { PageProps } from './$types';

	let { data, form }: PageProps = $props();
	const day = (d: Date | null) => (d ? new Date(d).toISOString().slice(0, 10) : '—');
	const live = $derived(data.keys.filter((k) => !k.revokedAt));
	const revoked = $derived(data.keys.filter((k) => k.revokedAt));
	const createError = $derived(form && 'error' in form && 'name' in form ? form.error : null);
</script>

<svelte:head><title>API keys · {page.data.brand?.name ?? 'LabelKit'}</title></svelte:head>

<div class="container">
	<section class="stack">
		<div class="eyebrow"><span>{data.orgName}</span></div>
		<h1 class="title">API keys</h1>
		<a class="linkish" href="/docs">API reference and examples</a>
		<a class="linkish" href="/org/webhooks">Manage webhooks and view deliveries</a>
		<p class="soft">
			Keys for the LabelKit API at <code>/v1</code>. Use a separate key for each integration. Keep
			AI tools on read access. Send the key as
			<code>Authorization: Bearer lk_…</code>.
		</p>
	</section>

	{#if form && 'created' in form && form.created}
		<div class="alert ok" role="status">
			<p>
				Key <strong>{form.created.name}</strong> created. Copy it now: it is not shown again.
			</p>
			<p><code>{form.created.key}</code></p>
		</div>
	{/if}
	{#if form && 'error' in form && form.error}
		<div id="create-error" class="alert error" role="alert">{form.error}</div>
	{/if}

	<section class="stack">
		<h2 class="h2">New key</h2>
		<form method="POST" action="?/create" class="stack">
			<Field.Field class="max-w-[480px]">
				<Field.Label for="key-name">Name</Field.Label>
				<Input
					id="key-name"
					name="name"
					maxlength={60}
					required
					placeholder="Website sync"
					value={createError && form && 'name' in form ? form.name : ''}
					aria-invalid={createError ? true : undefined}
					aria-describedby={createError ? 'create-error' : undefined}
				/>
			</Field.Field>
			<Field.Set>
				<Field.Legend>Scopes</Field.Legend>
				{#each data.scopes as scope (scope)}
					<Field.Field orientation="horizontal" class="w-fit">
						<Checkbox
							id="scope-{scope}"
							name="scopes"
							value={scope}
							checked={scope === 'catalog:read'}
						/>
						<Field.Label for="scope-{scope}" class="font-mono">{scope}</Field.Label>
					</Field.Field>
				{/each}
				<Field.Field orientation="horizontal" class="w-fit">
					<Checkbox id="webhook" name="webhook" value={data.orgId} />
					<Field.Label for="webhook">webhooks:manage</Field.Label>
				</Field.Field>
				<p class="soft">
					Issue a separate key for each webhook integration. Clear all other scopes. This key can
					send catalogue change notifications to external endpoints.
				</p>
			</Field.Set>
			<Field.Set>
				<Field.Legend>Trusted catalogue integration</Field.Legend>
				<p class="soft">
					Keys issued before this change can no longer create records. Issue a new key for each
					trusted integration. Anyone with this key can create artists, recordings, releases and
					tracks without review. Never share it with AI tools. Use a separate key for processing.
				</p>
				<Field.Field orientation="horizontal" class="w-fit">
					<Checkbox id="integration" name="integration" value={data.orgId} />
					<Field.Label for="integration">
						I authorise this named integration to create catalogue records for {data.orgName} (catalog:write).
					</Field.Label>
				</Field.Field>
			</Field.Set>
			<div><Button type="submit" variant="primary">Create key</Button></div>
		</form>
	</section>

	<section class="stack">
		<h2 class="h2">Live keys</h2>
		{#if live.length === 0}
			<p class="soft">No live keys.</p>
		{:else}
			<div class="table-wrap">
				<table class="data">
					<thead>
						<tr>
							<th>Name</th><th>Key</th><th>Scopes</th><th>Created</th><th>Last used</th><th></th>
						</tr>
					</thead>
					<tbody>
						{#each live as key (key.id)}
							<tr>
								<td>{key.name}</td>
								<td><code>lk_{key.prefix}_…</code></td>
								<td>
									{key.scopes.join(', ') || 'No access'}{#if key.legacyWrite}
										· Create disabled{/if}{#if key.scopes.includes('catalog:write')}
										· Trusted integration{/if}
								</td>
								<td>{day(key.createdAt)}</td>
								<td>{day(key.lastUsedAt)}</td>
								<td>
									<form method="POST" action="?/revoke">
										<input type="hidden" name="id" value={key.id} />
										<Button type="submit" variant="link">Revoke</Button>
									</form>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{/if}
		{#if revoked.length}
			<p class="soft">{revoked.length} revoked {revoked.length === 1 ? 'key' : 'keys'}.</p>
		{/if}
	</section>
</div>
