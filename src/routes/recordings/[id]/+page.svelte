<script lang="ts">
	import RecordingFields from '#lib/components/RecordingFields.svelte';
	import Credits from '#lib/components/Credits.svelte';
	import Masters from '#lib/components/Masters.svelte';
	import Ownership from '#lib/components/Ownership.svelte';
	import RecordingAnalysis from '#lib/components/RecordingAnalysis.svelte';
	import { Button } from '#lib/components/ui/button/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import * as NativeSelect from '#lib/components/ui/native-select/index.js';
	import { aiUseText } from '#lib/ai-use.js';
	import type { PageProps } from './$types';

	let { data, form }: PageProps = $props();
	const rec = $derived(data.recording);
	const errors = $derived<Record<string, string>>(
		form && 'errors' in form && form.errors ? form.errors : {}
	);
	const values = $derived<Record<string, string>>(
		form && 'values' in form && form.values ? form.values : {}
	);
	const failed = (a: string) => form && 'action' in form && form.action === a && !form.ok;
	const saved = $derived(form && 'action' in form && form.action === 'save' && form.ok);
	const runFailed = $derived(failed('runAnalysis'));
	const runError = $derived(
		runFailed ? (Object.values(errors)[0] ?? 'Could not queue the analysis job.') : null
	);
	const runQueued = $derived(
		!!(form && 'action' in form && form.action === 'runAnalysis' && form.ok)
	);

	function fmt(ms: number | null) {
		if (ms == null) return '';
		const s = Math.round(ms / 1000);
		return `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`;
	}
	/** A save error that names a field, shown under that field; the rest go under the form. */
	const FIELDS = [
		'title',
		'versionTitle',
		'isrc',
		'duration',
		'genre',
		'subgenre',
		'aiUse',
		'aiUseParts'
	];
	const saveFormErrors = $derived(
		failed('save')
			? Object.entries(errors)
					.filter(([k]) => !FIELDS.includes(k))
					.map(([, m]) => m)
			: []
	);

	const ROLES = [
		'main',
		'featured',
		'remixer',
		'producer',
		'writer',
		'composer',
		'mixer',
		'mastering'
	];
	const mains = $derived(data.credits.filter((c) => c.role === 'main'));
</script>

<div class="container">
	<section class="stack">
		<div class="eyebrow">
			<span class="tag">Recording</span>
			<span>{rec.isrc}</span>
			{#if rec.durationMs}<span>{fmt(rec.durationMs)}</span>{/if}
			{#if rec.subgenre || rec.genre}<span>{rec.subgenre ?? rec.genre}</span>{/if}
		</div>
		<h1 class="display">
			{rec.title}
			{#if rec.versionTitle}
				<span class="muted" style="display: block; font-size: 0.4em; font-weight: 500">
					{rec.versionTitle}
				</span>
			{/if}
		</h1>
		{#if mains.length}
			<div class="byline">
				by {#each mains as c, i (c.id)}{#if i},
					{/if}<a href="/artists/{c.partyId}">{c.name}</a>{/each}
			</div>
		{/if}
	</section>

	<div class="split">
		<div class="side stack">
			<section aria-labelledby="on-releases">
				<h2 id="on-releases" class="h2">On releases</h2>
				<dl class="facts">
					{#each data.releases as r (r.id)}
						<dt class="mono">{r.releaseDate ?? '—'} · #{r.position}</dt>
						<dd><a href="/releases/{r.id}" class="plain" style="font-weight: 600">{r.title}</a></dd>
					{/each}
				</dl>
			</section>
			<section aria-labelledby="ai-use">
				<h2 id="ai-use" class="h2">Generative AI</h2>
				<p>{aiUseText(rec.aiUse, rec.aiUseParts)}</p>
			</section>
		</div>

		<div class="main">
			{#if data.can.edit}
				<form method="POST" action="?/save" class="stack" aria-labelledby="details-h">
					<h2 id="details-h" class="h2">Details</h2>
					<input type="hidden" name="updatedAt" value={rec.updatedAt.toISOString()} />
					<RecordingFields
						recording={rec}
						values={failed('save') ? values : {}}
						errors={failed('save') ? errors : {}}
					/>
					<!-- Lines the button up with the controls: the 140 px label column plus the 20 px gap. -->
					<div class="sm:pl-[160px]">
						<Button type="submit" variant="primary">Save</Button>
					</div>
					{#if saveFormErrors.length}
						<div class="alert error" role="alert">{saveFormErrors.join('\n')}</div>
					{:else if saved}
						<div class="alert ok" role="status">Saved.</div>
					{/if}
				</form>
			{/if}

			<section class="stack" aria-labelledby="works-h">
				<h2 id="works-h" class="h2">Composition</h2>
				{#if data.compositions.length}
					<ul class="stack" style="gap: 6px; list-style: none; padding: 0; margin: 0">
						{#each data.compositions as c (c.id)}
							<li>
								<a href="/compositions/{c.id}" class="plain" style="font-weight: 600">{c.title}</a>
								{#if c.iswc}<span class="mono muted"> · {c.iswc}</span>{/if}
							</li>
						{/each}
					</ul>
				{:else}
					<p class="soft">Not linked to a composition yet.</p>
				{/if}
				{#if data.compositionChoices}
					<div class="row" style="flex-wrap: wrap; gap: 24px; align-items: flex-end">
						<form method="POST" action="?/newComposition" class="inline-form">
							<label for="comp-title" class="sr-only">New composition title</label>
							<Input
								id="comp-title"
								name="title"
								class="w-auto"
								value={failed('newComposition') ? values.title : rec.title}
								required
							/>
							<label for="comp-iswc" class="sr-only">ISWC</label>
							<Input
								id="comp-iswc"
								name="iswc"
								class="w-[170px] font-mono"
								placeholder="ISWC (optional)"
								value={failed('newComposition') ? values.iswc : ''}
							/>
							<Button type="submit" size="small">New composition</Button>
						</form>
						{#if data.compositionChoices.length}
							<form method="POST" action="?/linkComposition" class="inline-form">
								<label for="comp-link" class="sr-only">Existing composition</label>
								<NativeSelect.Root id="comp-link" name="compositionId" required size="sm">
									<NativeSelect.Option value="">Link existing…</NativeSelect.Option>
									{#each data.compositionChoices.filter((c) => !data.compositions.some((x) => x.id === c.id)) as c (c.id)}
										<NativeSelect.Option value={c.id}>
											{c.title}{c.iswc ? ` (${c.iswc})` : ''}
										</NativeSelect.Option>
									{/each}
								</NativeSelect.Root>
								<Button type="submit" size="small">Link</Button>
							</form>
						{/if}
					</div>
					{#if failed('newComposition') || failed('linkComposition')}
						<div class="alert error" role="alert">
							{Object.entries(errors)
								.map(([k, m]) => (k === 'form' ? m : `${k}: ${m}`))
								.join('\n')}
						</div>
					{/if}
				{/if}
			</section>

			<section class="stack" aria-labelledby="master-file-h">
				<h2 id="master-file-h" class="h2">Master file</h2>
				<Masters
					recordingId={rec.id}
					masters={data.masters}
					canUpload={data.can.uploadMaster}
					canDelete={data.can.deleteMaster}
					enabled={data.uploadsEnabled}
				/>
			</section>

			<section class="stack" aria-labelledby="analysis-h">
				<h2 id="analysis-h" class="h2">Analysis</h2>
				<RecordingAnalysis
					recordingId={rec.id}
					analysis={data.analysis}
					canRun={data.can.runAnalysis}
					previewPlayable={data.previewPlayable}
					{runError}
					queued={runQueued}
				/>
			</section>

			{#if data.ownership}
				<section class="stack" aria-labelledby="master-h">
					<h2 id="master-h" class="h2">Master ownership</h2>
					<Ownership
						groups={data.ownership}
						options={data.holders}
						action="setMaster"
						errors={failed('setMaster') ? errors : {}}
						values={failed('setMaster') ? values : {}}
						saved={!!(form && 'action' in form && form.action === 'setMaster' && form.ok)}
					/>
				</section>
			{/if}

			<section class="stack" aria-labelledby="credits-h">
				<h2 id="credits-h" class="h2">Credits</h2>
				<Credits
					credits={data.credits}
					canEdit={data.can.edit}
					canApprove={data.can.approve}
					roles={ROLES}
					errors={failed('addCredit') || failed('removeCredit') || failed('approveCredit')
						? errors
						: {}}
					values={failed('addCredit') ? values : {}}
				/>
			</section>
		</div>
	</div>
</div>
