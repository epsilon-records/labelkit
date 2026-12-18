<script lang="ts">
	import { page } from '$app/state';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const show = (v: unknown) =>
		v === null || v === undefined ? '—' : typeof v === 'object' ? JSON.stringify(v) : String(v);
	const when = (d: Date) => {
		const t = d.toISOString();
		return `${t.slice(8, 10)}/${t.slice(5, 7)}/${t.slice(0, 4)} ${t.slice(11, 16)}`;
	};
	const WHO = { user: 'a member', agent: 'an agent', system: 'the system' } as const;
</script>

<svelte:head><title>Inbox · {page.data.brand?.name ?? 'LabelKit'}</title></svelte:head>

<div class="container">
	<section class="spread">
		<div class="stack">
			<div class="eyebrow"><span>{data.orgName}</span><span>{data.proposals.length}</span></div>
			<h1 class="title">Inbox</h1>
		</div>
	</section>
	<p class="soft">
		Changes proposed to {data.orgName}'s catalogue, with what each would change. Nothing here has
		been applied. Accepting and rejecting arrive in a later step.
	</p>

	{#if data.proposals.length === 0}
		<p class="soft">No proposed changes are waiting.</p>
	{:else}
		{#each data.proposals as p (p.id)}
			<section class="stack">
				<div class="eyebrow">
					<span>{p.entity} · {p.entityId}</span>
					<span>{p.risk === 'sensitive' ? 'Needs a person' : 'Low risk'}</span>
				</div>
				<p class="soft">
					Proposed by {WHO[p.proposedByKind]} on {when(p.createdAt)} UTC.
					{#if p.reason}{p.reason}{/if}
				</p>
				<div class="table-wrap">
					<table class="data" style="min-width: 520px">
						<thead><tr><th>Field</th><th>Before</th><th>After</th></tr></thead>
						<tbody>
							{#each p.changes as c (c.field)}
								<tr>
									<td class="mono">{c.field}</td><td>{show(c.before)}</td><td>{show(c.after)}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			</section>
		{/each}
	{/if}
</div>
