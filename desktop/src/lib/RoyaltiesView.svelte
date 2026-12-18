<script lang="ts">
	// Royalties: sales reports in, statements out, payouts prepared for a person to approve.
	import { ask, open, save } from '@tauri-apps/plugin-dialog';
	import { onMount } from 'svelte';
	import {
		api,
		type ReleaseSummary,
		euDate,
		isoDate,
		money,
		royalties,
		type Entry,
		type PayeeSummary,
		type PayoutRun,
		type ReportMapping,
		type ReportRow,
		type Statement
	} from './api';

	type Props = { onerror: (m: string) => void; onok: (m: string) => void };
	let { onerror, onok }: Props = $props();

	let payees = $state<PayeeSummary[]>([]);
	let reports = $state<ReportRow[]>([]);
	let statements = $state<Statement[]>([]);
	let payouts = $state<PayoutRun[]>([]);

	let loadSeq = 0;
	async function load() {
		const seq = ++loadSeq;
		try {
			const o = await royalties.overview();
			if (seq !== loadSeq) return;
			payees = o.payees;
			enabled = new Set(o.recoupment_releases);
			reports = o.reports;
			statements = o.statements;
			payouts = o.payouts;
			if (selected) await loadEntries(selected);
		} catch (e) {
			if (seq === loadSeq) onerror(String(e));
		}
	}
	onMount(load);

	const run = (f: () => Promise<unknown>, ok?: string) => async () => {
		try {
			await f();
			if (ok) onok(ok);
		} catch (e) {
			onerror(String(e));
		}
		// Reload either way: an approval can succeed and its file still fail to save, and
		// the run must then show as approved with its "Payment file…" button.
		await load();
	};

	// ---- report import: pick the file, map its columns once per source, give its period
	type Draft = {
		path: string;
		file: string;
		source: string;
		headers: string[];
		sample: string[][];
		start: string;
		end: string;
		map: ReportMapping;
	};
	let draft = $state<Draft | null>(null);
	let source = $state(localStorage.getItem('reportSource') ?? '');

	function guess(headers: string[], ...words: string[]) {
		return headers.find((h) => words.some((w) => h.toLowerCase().includes(w))) ?? null;
	}

	let previewSeq = 0;
	async function pickReport() {
		const seq = ++previewSeq;
		const pickedSource = source.trim();
		if (!source.trim()) {
			onerror('Name the source first, such as your distributor.');
			return;
		}
		const path = await open({
			filters: [{ name: 'Sales report', extensions: ['csv', 'txt', 'tsv'] }]
		});
		if (typeof path !== 'string' || seq !== previewSeq) return;
		try {
			const { file_name, preview } = await royalties.preview(path, pickedSource);
			if (seq !== previewSeq) return;
			const h = preview.headers;
			const map: ReportMapping = preview.saved ?? {
				isrc: guess(h, 'isrc'),
				upc: guess(h, 'upc', 'ean', 'barcode', 'icpn'),
				store: guess(h, 'store', 'retailer', 'dsp', 'platform', 'shop'),
				territory: guess(h, 'country', 'territory'),
				units: guess(h, 'quantity', 'units', 'qty', 'streams'),
				net:
					guess(h, 'net') ??
					guess(
						h.filter((v) => !/gross/i.test(v)),
						'revenue',
						'royalt',
						'amount',
						'earning'
					) ??
					'',
				gross: null,
				fee_percent: null,
				currency_column: guess(h, 'currency'),
				currency: null,
				decimal: preview.delimiter === ';' ? ',' : '.'
			};
			localStorage.setItem('reportSource', pickedSource);
			draft = {
				path,
				file: file_name,
				source: pickedSource,
				headers: h,
				sample: preview.sample,
				start: '',
				end: '',
				map
			};
		} catch (e) {
			if (seq === previewSeq) onerror(String(e));
		}
	}

	async function importDraft(event: SubmitEvent) {
		event.preventDefault();
		if (!draft) return;
		try {
			const r = await royalties.import(
				draft.path,
				draft.source,
				isoDate(draft.start),
				isoDate(draft.end),
				{
					...draft.map,
					fee_percent: draft.map.gross ? null : draft.map.fee_percent?.trim() || null,
					currency: draft.map.currency_column ? null : draft.map.currency
				}
			);
			const totals = Object.entries(r.totals)
				.map(([c, m]) => money(m, c))
				.join(', ');
			onok(
				`Imported ${r.rows} rows (${totals}). ${r.unmatched ? `${r.unmatched} match no release yet.` : ''}`
			);
			for (const p of r.problems.slice(0, 3)) onerror(p);
			draft = null;
			await load();
		} catch (e) {
			onerror(String(e));
		}
	}

	const fields: [keyof ReportMapping, string, boolean][] = [
		['net', 'Net amount', true],
		['gross', 'Gross amount', false],
		['isrc', 'ISRC', false],
		['upc', 'UPC / EAN', false],
		['store', 'Store', false],
		['territory', 'Country', false],
		['units', 'Units', false],
		['currency_column', 'Currency column', false]
	];

	// ---- statements
	let expanded = $state<string | null>(null);
	let periodStart = $state('');
	let periodEnd = $state('');
	async function closePeriod(event: SubmitEvent) {
		event.preventDefault();
		const yes = await ask(
			`Close the period ${periodStart} to ${periodEnd}? Statements are issued for everyone with activity, and the period can't be reopened. A correction goes in the next period.`,
			{
				title: 'Close royalty period',
				kind: 'warning',
				okLabel: 'Close period',
				cancelLabel: 'Not yet'
			}
		);
		if (!yes) return;
		await run(async () => {
			const r = await royalties.closePeriod(isoDate(periodStart), isoDate(periodEnd));
			onok(`Issued ${r.statements} statement(s) from ${r.reports} report(s).`);
			periodStart = periodEnd = '';
		})();
	}
	async function savePdf(s: Statement) {
		const path = await save({
			defaultPath: `${s.payee} ${s.period_end} statement.pdf`.replace(/[^\p{L}\p{N} ._-]/gu, ''),
			filters: [{ name: 'PDF', extensions: ['pdf'] }]
		});
		if (path) await run(() => royalties.savePdf(s.id, path), 'Statement saved.')();
	}

	// ---- payees
	let selected = $state<string | null>(null);
	let entries = $state<Entry[]>([]);
	let newPayee = $state('');
	let email = $state('');
	let iban = $state('');
	let enabled = $state(new Set<string>());
	let releaseOptions = $state<ReleaseSummary[]>([]);
	let advanceRelease = $state('');
	let entry = $state({ amount: '', currency: 'EUR', date: '', note: '' });
	const current = $derived(payees.find((p) => p.payee.id === selected));
	// Entries shown always belong to `entriesFor`; a reply for an earlier pick is dropped.
	let entriesFor = $state<string | null>(null);
	let entrySeq = 0;
	async function loadEntries(id: string) {
		const seq = ++entrySeq;
		try {
			const list = await royalties.entries(id);
			if (selected === id && seq === entrySeq) {
				entries = list;
				entriesFor = id;
			}
		} catch (e) {
			if (selected === id && seq === entrySeq) onerror(String(e));
		}
	}
	async function openPayee(id: string) {
		selected = id;
		advanceRelease = '';
		entries = [];
		entriesFor = null;
		const p = payees.find((x) => x.payee.id === id);
		email = p?.payee.email ?? '';
		iban = p?.payee.iban ?? '';
		await loadEntries(id);
		try {
			releaseOptions = await api.listReleases('');
		} catch (e) {
			onerror(String(e));
		}
	}

	// ---- payouts
	let payoutCurrency = $state('EUR');
	let minimum = $state('50');
	let approver = $state('');
	let reference = $state('');
	const openRun = $derived(payouts.find((p) => !p.approved_at));
	async function exportRun(r: PayoutRun) {
		const path = await save({
			defaultPath: `payout ${(r.approved_at ?? r.created_at).slice(0, 10)}.csv`,
			filters: [{ name: 'CSV', extensions: ['csv'] }]
		});
		if (path) await run(() => royalties.exportPayout(r.id, path), 'Payment file saved.')();
	}
	async function approve(r: PayoutRun) {
		const total = r.items.reduce((a, i) => a + i.amount_micros, 0);
		const yes = await ask(
			`Approve paying ${r.items.length} payee(s) ${money(total, r.currency)} in total? LabelKit records the payments and writes a payment file for your bank or payout provider. It sends no money itself.`,
			{ title: 'Approve payout run', kind: 'warning', okLabel: 'Approve', cancelLabel: 'Cancel' }
		);
		if (!yes) return;
		const path = await save({
			defaultPath: `payout ${r.created_at.slice(0, 10)}.csv`,
			filters: [{ name: 'CSV', extensions: ['csv'] }]
		});
		if (path)
			await run(
				() => royalties.approvePayout(r.id, approver, reference, path),
				'Payout approved and payment file saved.'
			)();
	}
</script>

<div class="wrap">
	<h1>Royalties</h1>

	<section aria-labelledby="rep-h">
		<h2 id="rep-h">Sales reports</h2>
		<div class="line">
			<input
				bind:value={source}
				oninput={() => previewSeq++}
				placeholder="Source, such as your distributor"
				aria-label="Report source"
			/>
			<button class="btn primary" type="button" onclick={pickReport}>Import report…</button>
			<button
				class="btn"
				type="button"
				onclick={run(async () => {
					const { matched, blocked, first_conflict } = await royalties.rematch();
					if (blocked)
						onerror(
							`${matched} matched. ${blocked} left unmatched. ${first_conflict} Check the catalogue before matching again.`
						);
					else onok(`${matched} row(s) matched.`);
				})}
			>
				Match again
			</button>
		</div>
		{#if reports.length}
			<table>
				<thead>
					<tr>
						<th>Period</th><th>Source</th><th>File</th><th class="n">Rows</th><th class="n">
							No release
						</th><th class="n">Net</th><th></th>
					</tr>
				</thead>
				<tbody>
					{#each reports as r (r.id)}
						<tr>
							<td class="mono">{euDate(r.period_start)} – {euDate(r.period_end)}</td>
							<td>{r.source}</td>
							<td>{r.file_name}</td>
							<td class="n mono">{r.rows}</td>
							<td class="n mono" class:warn={r.unmatched}>{r.unmatched}</td>
							<td class="n mono">
								{Object.entries(r.totals)
									.map(([c, m]) => money(m, c))
									.join(', ')}
							</td>
							<td>
								{#if r.closed}<span class="tag">On statements</span>{:else}
									<button
										class="btn small"
										type="button"
										onclick={run(() => royalties.removeReport(r.id), 'Report removed.')}
									>
										Remove
									</button>
								{/if}
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="quiet">
				No reports yet. Import your distributor's CSV sales report; you map its columns once per
				source.
			</p>
		{/if}
	</section>

	<section aria-labelledby="st-h">
		<h2 id="st-h">Statements</h2>
		<form class="line" onsubmit={closePeriod}>
			<input
				bind:value={periodStart}
				placeholder="From DD-MM-YYYY"
				aria-label="Period start"
				required
			/>
			<input bind:value={periodEnd} placeholder="To DD-MM-YYYY" aria-label="Period end" required />
			<button class="btn primary" type="submit">Close period and issue statements</button>
		</form>
		{#if statements.length}
			<table>
				<thead>
					<tr>
						<th>Period</th><th>Payee</th><th class="n">Opening</th><th class="n">Earned</th><th
							class="n"
						>
							Charges
						</th><th class="n">Paid</th><th class="n">Closing</th><th></th>
					</tr>
				</thead>
				<tbody>
					{#each statements as s (s.id)}
						<tr>
							<td class="mono">{euDate(s.period_end)}</td>
							<td>
								{s.payee}{#if s.separate.length}
									· Advance balance{/if}
							</td>
							<td class="n mono">{s.totals[0]}</td>
							<td class="n mono">{s.totals[1]}</td>
							<td class="n mono">{s.totals[2]}</td>
							<td class="n mono">{s.totals[3]}</td>
							<td class="n mono" class:warn={s.closing_micros < 0}>
								<strong>{s.totals[4]}</strong>
							</td>
							<td>
								<button
									class="btn small"
									type="button"
									aria-expanded={expanded === s.id}
									onclick={() => (expanded = expanded === s.id ? null : s.id)}
								>
									Releases
								</button>
								<button class="btn small" type="button" onclick={() => savePdf(s)}>PDF…</button>
							</td>
						</tr>
						{#each s.separate as scope (scope.original_draft)}
							<tr>
								<td class="mono">{euDate(s.period_end)}</td>
								<td>{s.payee} · {scope.name}</td>
								<td class="n mono">{scope.totals[0]}</td>
								<td class="n mono">{scope.totals[1]}</td>
								<td class="n">—</td><td class="n">—</td>
								<td class="n mono"><strong>{scope.totals[2]}</strong></td>
								<td>Separate</td>
							</tr>
						{/each}
						{#if expanded === s.id}
							<tr>
								<td colspan="8">
									{#await royalties.breakdown(s.id)}
										Loading releases…
									{:then rows}
										{#if rows.length}
											<table>
												<thead>
													<tr>
														<th>Release</th><th class="n">Gross</th><th class="n">
															Distributor fee
														</th><th class="n">Reported net</th><th class="n">Artist share</th>
													</tr>
												</thead>
												<tbody>
													{#each rows as row, index (index)}
														<tr>
															<td>
																{row.release} ({row.upc}){#if row.terms}<p
																		style="overflow-wrap:anywhere;white-space:pre-line"
																	>
																		{row.terms}
																	</p>{/if}
															</td>
															<td class="n">
																{row.gross ?? 'Unknown'}{#if row.gross}<br />{row.basis}{/if}
															</td>
															<td class="n">{row.fee ?? 'Unknown'}</td>
															<td class="n">{row.net}</td>
															<td class="n">{row.artist} ({row.percent}%)</td>
														</tr>
													{/each}
												</tbody>
											</table>
											<p class="quiet">
												Derived gross uses the source fee. Distributor fee is gross less reported
												net. Both are unknown if any sale lacks gross and a rate.
											</p>
										{:else}
											No sales this period.
										{/if}
									{:catch error}
										{String(error)}
									{/await}
								</td>
							</tr>
						{/if}
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="quiet">
				No statements yet. Give each release its splits, import the period's reports, then close the
				period.
			</p>
		{/if}
	</section>

	<section aria-labelledby="py-h" class="split">
		<div>
			<h2 id="py-h">Payees</h2>
			<form
				class="line"
				onsubmit={(e) => {
					e.preventDefault();
					run(async () => {
						await openPayee(await royalties.addPayee(newPayee));
						newPayee = '';
					})();
				}}
			>
				<input bind:value={newPayee} placeholder="Name" aria-label="New payee" />
				<button class="btn" type="submit">Add payee</button>
			</form>
			<ul class="payees">
				{#each payees as p (p.payee.id)}
					<li>
						<button
							type="button"
							class:sel={p.payee.id === selected}
							onclick={() => openPayee(p.payee.id)}
						>
							<span>{p.payee.name}</span>
							<span class="mono">
								{#if p.separate.length}Advance balance ·
								{/if}
								{Object.entries(p.balances)
									.map(([c, m]) => money(m, c))
									.join(', ') || '—'}
								{#each p.separate as scope (scope.original_draft)}
									<br />{scope.name} · {scope.totals[2]}
								{/each}
							</span>
						</button>
					</li>
				{:else}
					<li class="quiet">Payees appear when you give a release a split.</li>
				{/each}
			</ul>
		</div>
		{#if current}
			<div class="panel">
				<h3>{current.payee.name}</h3>
				<form
					class="grid2"
					onsubmit={(e) => {
						e.preventDefault();
						run(
							() => royalties.updatePayee(current.payee.id, email || null, iban || null),
							'Saved.'
						)();
					}}
				>
					<label>Email <input bind:value={email} autocomplete="off" /></label>
					<label>
						IBAN <input bind:value={iban} class="mono" autocomplete="off" spellcheck="false" />
					</label>
					<button class="btn" type="submit">Save</button>
				</form>
				{#if enabled.size}
					<h4>Record an issued advance</h4>
					<p>Close the advance separately, then verify its signed terms before closing earnings.</p>
					<form
						class="grid2"
						onsubmit={(e) => {
							e.preventDefault();
							run(async () => {
								await royalties.addEntry({
									payeeId: current.payee.id,
									releaseId: advanceRelease,
									kind: 'advance',
									amount: entry.amount,
									currency: entry.currency,
									onDate: isoDate(entry.date),
									note: entry.note || null
								});
								entry = { ...entry, amount: '', note: '' };
							}, 'Entry added.')();
						}}
					>
						<label>
							Release<select required bind:value={advanceRelease}>
								<option value="">Choose a release</option>
								{#each releaseOptions.filter((r) => enabled.has(r.id)) as r (r.id)}
									<option value={r.id}>{r.title} · {r.upc}</option>
								{/each}
							</select>
						</label>
						<label>Amount <input bind:value={entry.amount} class="mono" required /></label>
						<label>
							Currency <input bind:value={entry.currency} class="mono" maxlength="3" required />
						</label>
						<label>Date <input bind:value={entry.date} placeholder="DD-MM-YYYY" required /></label>
						<label class="wide">Note <input bind:value={entry.note} /></label>
						<button class="btn" type="submit">Add</button>
					</form>
				{:else}
					<p>
						Recoupment is off. A local administrator can enable it separately for each validated
						label.
					</p>
				{/if}
				<h4>Ledger</h4>
				<table>
					<tbody>
						{#each entriesFor === current.payee.id ? entries : [] as e (e.id)}
							<tr>
								<td class="mono">{euDate(e.on_date)}</td>
								<td>
									{e.kind}{#if e.kind === 'advance' && e.statement_id}<br />Ledger ID · {e.id}{/if}
								</td>
								<td>{e.release ?? ''}{e.note ? ` · ${e.note}` : ''}</td>
								<td class="n mono">{money(e.amount_micros, e.currency)}</td>
								<td>
									{#if !e.statement_id && e.kind !== 'royalty' && e.kind !== 'payment'}
										<button
											class="btn small"
											type="button"
											onclick={run(() => royalties.removeEntry(e.id))}
										>
											Remove
										</button>
									{/if}
								</td>
							</tr>
						{:else}
							<tr><td class="quiet">Nothing yet.</td></tr>
						{/each}
					</tbody>
				</table>
			</div>
		{/if}
	</section>

	<section aria-labelledby="po-h">
		<h2 id="po-h">Payouts</h2>
		<p class="quiet">
			A payout run lists everyone owed at least the minimum. You approve it, and LabelKit records
			the payments and writes a file for your bank or payout provider. LabelKit never moves money.
		</p>
		{#if openRun}
			<div class="panel">
				<h3>Run of {euDate(openRun.created_at)} · {openRun.currency}</h3>
				<table>
					<tbody>
						{#each openRun.items as i (i.payee_id)}
							<tr>
								<td>{i.payee}</td><td class="mono" class:warn={!i.iban}>
									{i.iban ?? 'IBAN missing'}
								</td><td class="n mono">{money(i.amount_micros, openRun.currency)}</td>
							</tr>
						{:else}
							<tr><td class="quiet">Nobody is owed the minimum.</td></tr>
						{/each}
					</tbody>
				</table>
				<div class="line">
					<input bind:value={approver} placeholder="Your name" aria-label="Approved by" />
					<input bind:value={reference} placeholder="Payment reference" aria-label="Reference" />
					<button
						class="btn primary"
						type="button"
						disabled={!openRun.items.length}
						onclick={() => approve(openRun)}
					>
						Approve…
					</button>
					<button
						class="btn"
						type="button"
						onclick={run(() => royalties.discardPayout(openRun.id), 'Run discarded.')}
					>
						Discard
					</button>
				</div>
			</div>
		{:else}
			<form
				class="line"
				onsubmit={(e) => {
					e.preventDefault();
					run(() => royalties.preparePayout(payoutCurrency, minimum))();
				}}
			>
				<input bind:value={payoutCurrency} class="mono short" maxlength="3" aria-label="Currency" />
				<input bind:value={minimum} class="mono short" aria-label="Minimum" />
				<button class="btn primary" type="submit">Prepare payout run</button>
			</form>
		{/if}
		{#each payouts.filter((p) => p.approved_at) as p (p.id)}
			<p class="quiet line">
				<span>
					{euDate(p.approved_at)} · {p.items.length} payee(s) ·
					{money(
						p.items.reduce((a, i) => a + i.amount_micros, 0),
						p.currency
					)} · approved by {p.approved_by}
				</span>
				<button class="btn small" type="button" onclick={() => exportRun(p)}>Payment file…</button>
			</p>
		{/each}
	</section>
</div>

{#if draft}
	<div class="scrim">
		<div class="dialog" role="dialog" aria-modal="true" aria-labelledby="map-h">
			<form class="form" onsubmit={importDraft}>
				<h2 id="map-h">Import {draft.file}</h2>
				<p class="quiet">
					Match the report's columns once; LabelKit remembers them for {draft.source}.
				</p>
				<div class="grid2">
					<label>
						Period from <input bind:value={draft.start} placeholder="DD-MM-YYYY" required />
					</label>
					<label>to <input bind:value={draft.end} placeholder="DD-MM-YYYY" required /></label>
					{#each fields as [key, label, required] (key)}
						<label>
							{label}
							<select
								value={draft.map[key] ?? ''}
								{required}
								onchange={(e) => {
									const v = (e.currentTarget as HTMLSelectElement).value;
									if (draft)
										(draft.map as Record<string, unknown>)[key] = v || (required ? '' : null);
								}}
							>
								<option value="">{required ? 'Choose column' : '—'}</option>
								{#each draft.headers as h (h)}<option value={h}>{h}</option>{/each}
							</select>
						</label>
					{/each}
					{#if !draft.map.gross}
						<label>
							Distributor fee (%) for {draft.source}
							<input bind:value={draft.map.fee_percent} inputmode="decimal" placeholder="Unknown" />
							Leave blank if unknown. A saved rate derives gross for this import only and is suggested
							next time.
						</label>
					{/if}
					{#if !draft.map.currency_column}
						<label>
							Currency of the whole report <input
								bind:value={draft.map.currency}
								class="mono"
								maxlength="3"
								placeholder="EUR"
								required
							/>
						</label>
					{/if}
					<label>
						Decimal separator
						<select bind:value={draft.map.decimal}>
							<option value=".">. (1,234.56)</option>
							<option value=",">, (1.234,56)</option>
						</select>
					</label>
				</div>
				{#if draft.sample.length}
					<div class="sample">
						<table>
							<thead>
								<tr>
									{#each draft.headers as h (h)}<th>{h}</th>{/each}
								</tr>
							</thead>
							<tbody>
								{#each draft.sample as row, i (i)}<tr>
										{#each row as c, j (j)}<td>{c}</td>{/each}
									</tr>{/each}
							</tbody>
						</table>
					</div>
				{/if}
				<div class="buttons">
					<button class="btn" type="button" onclick={() => (draft = null)}>Cancel</button>
					<button class="btn primary" type="submit">Import</button>
				</div>
			</form>
		</div>
	</div>
{/if}

<style>
	.wrap {
		padding: var(--space-5) var(--space-6) var(--space-8);
		display: grid;
		gap: var(--space-6);
		max-width: 1100px;
	}
	h1 {
		font-size: var(--step-4);
		margin: 0;
	}
	h2 {
		font-size: var(--step-1);
		margin: 0 0 var(--space-3);
	}
	h3 {
		margin: 0 0 var(--space-3);
	}
	h4 {
		margin: var(--space-4) 0 var(--space-2);
		font-size: var(--step-0);
	}
	.line {
		display: flex;
		gap: var(--space-2);
		flex-wrap: wrap;
		margin-bottom: var(--space-3);
	}
	.line input {
		flex: 1;
		min-width: 160px;
	}
	.line input.short {
		flex: 0 0 90px;
		min-width: 0;
	}
	table {
		width: 100%;
		border-collapse: collapse;
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		overflow: hidden;
		font-size: var(--step--1);
	}
	th,
	td {
		text-align: left;
		padding: 6px var(--space-2);
		border-bottom: 1px solid color-mix(in srgb, var(--line) 18%, transparent);
	}
	th {
		font-weight: var(--weight-heading);
	}
	.n {
		text-align: right;
		white-space: nowrap;
	}
	.mono {
		font-family: var(--font-mono);
	}
	.warn {
		color: var(--danger);
	}
	.quiet {
		color: var(--muted);
		margin: 0;
	}
	.tag {
		font-size: var(--step--1);
		color: var(--muted);
	}
	.split {
		display: grid;
		grid-template-columns: minmax(240px, 320px) 1fr;
		gap: var(--space-5);
		align-items: start;
	}
	.payees {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--space-2);
	}
	.payees button {
		font: inherit;
		color: var(--text);
		width: 100%;
		display: flex;
		justify-content: space-between;
		gap: var(--space-2);
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		padding: var(--space-2) var(--space-3);
		cursor: pointer;
		text-align: left;
	}
	.payees button.sel {
		background: var(--accent);
		color: var(--on-accent);
		box-shadow: var(--shadow);
	}
	.panel {
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
		padding: var(--space-4);
		box-shadow: var(--shadow);
	}
	.grid2 {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: var(--space-2) var(--space-3);
		align-items: end;
	}
	.grid2 .wide {
		grid-column: span 2;
	}
	label {
		display: grid;
		gap: var(--space-1);
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
	}
	.scrim {
		position: fixed;
		inset: 0;
		background: rgb(0 0 0 / 0.35);
		display: grid;
		place-items: center;
		padding: var(--space-5);
	}
	.dialog {
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		box-shadow: var(--elev-pop);
		padding: var(--space-5);
		width: min(760px, 100%);
		max-height: 88vh;
		overflow: auto;
		display: grid;
		gap: var(--space-3);
	}
	.form {
		display: grid;
		gap: var(--space-3);
	}
	.dialog h2 {
		margin: 0;
	}
	.sample {
		overflow: auto;
		max-height: 200px;
	}
	.sample td,
	.sample th {
		white-space: nowrap;
	}
	.buttons {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-2);
	}
</style>
