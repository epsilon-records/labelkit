<script lang="ts">
	import { Button } from '#lib/components/ui/button/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import * as Field from '#lib/components/ui/field/index.js';
	import type { PageProps } from './$types';
	let { data, form }: PageProps = $props();
	type Hook = PageProps['data']['subscriptions'][number];
	const when = new Intl.DateTimeFormat('en-GB', {
		dateStyle: 'short',
		timeStyle: 'medium',
		timeZone: 'UTC',
		hour12: false
	});
	const endpoints = $derived(new Map(data.subscriptions.map((h) => [h.id, h.endpoint])));
</script>

<svelte:head><title>Webhooks · {data.orgName}</title></svelte:head>

{#snippet target(hook?: Hook)}
	<input type="hidden" name="org" value={data.orgId} />
	{#if hook}
		<input type="hidden" name="id" value={hook.id} />
		<input type="hidden" name="revision" value={hook.revision} />
	{/if}
{/snippet}

{#snippet settings(hook?: Hook)}
	{@const id = hook?.id ?? 'new'}
	<form method="POST" class="stack">
		{@render target(hook)}
		<Field.Field>
			<Field.Label for={'url-' + id}>HTTPS endpoint</Field.Label>
			<Input
				id={'url-' + id}
				type="url"
				name="endpoint"
				value={hook?.endpoint ?? ''}
				required
				maxlength={2048}
				placeholder="https://hooks.example.org/catalogue"
			/>
			<p class="soft">
				Use a public hostname on port 443. Leave out credentials, query parameters and fragments.
			</p>
		</Field.Field>
		<Field.Set>
			<Field.Legend>Catalogue events</Field.Legend>
			<div class="events">
				{#each data.events as event (event)}
					<Field.Field orientation="horizontal">
						<Checkbox
							id={id + event}
							name="events"
							value={event}
							checked={hook?.events.includes(event) ?? false}
						/>
						<Field.Label for={id + event}>{event}</Field.Label>
					</Field.Field>
				{/each}
			</div>
		</Field.Set>
		<div>
			<Button type="submit" name="operation" value={hook ? 'update' : 'create'} variant="primary">
				{hook ? 'Save changes' : 'Create subscription'}
			</Button>
		</div>
	</form>
{/snippet}

<div class="container">
	<section class="stack">
		<a class="linkish" href="/org/api-keys">API keys</a>
		<div class="eyebrow">{data.orgName}</div>
		<h1 class="title">Webhooks</h1>
		<p class="soft">
			Send signed change notifications to your integrations. <a
				class="linkish"
				href="/docs#operation-createWebhook"
			>
				API reference
			</a>
		</p>
		{#if form?.error}<p class="alert error" role="alert">{form.error}</p>{/if}
		{#if form?.message}<div class="alert ok" role="status">
				{form.message}
				{#if form.secret}<p>Copy your signing secret now. You will only see it once.</p>
					<code>{form.secret}</code>{/if}
			</div>{/if}
	</section>
	<section class="stack">
		<h2 class="h2">Subscriptions</h2>
		<details open={data.subscriptions.length === 0}>
			<summary>New subscription</summary>
			{@render settings()}
		</details>
		{#each data.subscriptions as hook (hook.id)}
			<article class="stack">
				<h3>{hook.endpoint}</h3>
				<p>{hook.enabled ? 'Active' : 'Disabled'} · <code>{hook.id}</code></p>
				<p class="soft">{hook.events.join(', ')}</p>
				{#if hook.enabled}
					<form method="POST">
						{@render target(hook)}
						<Button type="submit" name="operation" value="test">Send test event</Button>
					</form>
					<p class="soft">
						Queues a signed webhook.test event with no catalogue data. One test per minute.
					</p>
					<details>
						<summary>Manage subscription</summary>
						<p>
							Saving changes, rotating the secret or disabling cancels pending deliveries for the
							previous settings.
						</p>
						{@render settings(hook)}
						<form method="POST" class="stack">
							{@render target(hook)}
							<p>Rotation invalidates the current secret immediately. Disabling is permanent.</p>
							<div class="controls">
								<Button type="submit" name="operation" value="rotate">Rotate secret</Button>
								<Button type="submit" name="operation" value="disable" variant="danger">
									Disable
								</Button>
							</div>
						</form>
					</details>
				{/if}
			</article>
		{/each}
	</section>
	<section class="stack">
		<h2 class="h2">Delivery history</h2>
		<p class="soft">
			Latest 100 deliveries · UTC · <a class="linkish" href="/org/webhooks" data-sveltekit-reload>
				Refresh
			</a>
		</p>
		{#each data.history as entry (entry.id)}
			<article>
				<strong>{entry.event_type}</strong> · {entry.state}
				<p>
					Current endpoint · {endpoints.get(entry.subscription_id)} ·
					<code>{entry.subscription_id}</code>
				</p>
				<p class="soft">
					{when.format(new Date(entry.created_at))} · {entry.attempts}
					{entry.attempts === 1 ? 'attempt' : 'attempts'}{#if entry.status_code}
						· HTTP {entry.status_code}{/if}
				</p>
			</article>
		{:else}
			<p>No deliveries yet.</p>
		{/each}
	</section>
</div>

<style>
	.container {
		overflow-wrap: anywhere;
	}
	article,
	details {
		border-top: 1px solid var(--line);
		padding-block: 1rem;
	}
	summary {
		cursor: pointer;
		font-weight: 700;
		padding-block: 0.5rem;
	}
	.events {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr));
		gap: 0.75rem;
	}
	.controls {
		display: flex;
		flex-wrap: wrap;
		gap: 1rem;
	}
	form {
		margin-top: 1rem;
	}
</style>
