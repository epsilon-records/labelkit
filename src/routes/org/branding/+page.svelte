<script lang="ts">
	import { enhance } from '$app/forms';
	import type { SubmitFunction } from '$app/forms';
	import { onAccent } from '#lib/brand-colour.js';
	import { page } from '$app/state';
	import { Button } from '#lib/components/ui/button/index.js';
	import { Checkbox } from '#lib/components/ui/checkbox/index.js';
	import * as Field from '#lib/components/ui/field/index.js';
	import { Input } from '#lib/components/ui/input/index.js';
	import type { PageProps } from './$types';

	let { data, form }: PageProps = $props();
	const error = $derived(form && 'error' in form ? form.error : null);
	const field = $derived(form && 'field' in form ? form.field : null);
	// Mark only the input the error is about; an error with no field (e.g. not an owner) marks none.
	const invalid = (name: string) =>
		field === name ? { 'aria-invalid': true, 'aria-describedby': 'branding-error' } : {};
	let displayName = $derived(
		(form && 'displayName' in form ? form.displayName : data.displayName) ?? ''
	);
	let accent = $derived((form && 'accent' in form ? form.accent : data.accent) ?? '');
	const domainError = $derived(
		form && 'domainError' in form ? form.domainError : data.domain.error
	);
	const domainInput = $derived(form && 'domainInput' in form ? form.domainInput : '');
	let removeIcon = $derived(form && 'removeIcon' in form ? form.removeIcon === true : false);
	// Saved without a page reload, so a failed save leaves the form as the owner filled it in,
	// the chosen icon file included (a reload would empty the file input). A save redirects:
	// clear the form, then the redirect reloads everything with the new branding. A conflict
	// (another owner saved first) reloads the data so the form shows their version.
	const submit: SubmitFunction =
		() =>
		async ({ formElement, result, update }) => {
			if (result.type === 'redirect') formElement.reset();
			if (result.type === 'failure' && result.status === 409) files = new DataTransfer().files;
			await update({
				reset: false,
				refreshAll: result.type === 'failure' && result.status === 409
			});
		};
	let files = $state<FileList>();
	let upload = $state<string | null>(null);
	let invalidLogo = $state(false);
	$effect(() => {
		const file = files?.[0];
		upload = null;
		invalidLogo = false;
		if (!file) return;
		if (file.size > 32768) {
			invalidLogo = true;
			return;
		}
		const reader = new FileReader();
		reader.onload = () => {
			const png = String(reader.result).split(',')[1];
			const header = atob(png.slice(0, 32));
			const dimension = (offset: number) =>
				Array.from(header.slice(offset, offset + 4)).reduce((n, c) => n * 256 + c.charCodeAt(0), 0);
			const size = dimension(16);
			if (
				size !== dimension(20) ||
				size < data.iconMin ||
				size > data.iconMax ||
				!png?.startsWith('iVBORw0KGgo')
			) {
				invalidLogo = true;
				return;
			}
			upload = 'data:image/png;base64,' + png;
		};
		reader.onerror = () => {
			invalidLogo = true;
		};
		reader.readAsDataURL(file);
		return () => reader.abort();
	});
	const logo = $derived(removeIcon ? null : (upload ?? data.icon));
	const colour = $derived(
		/^#?[0-9a-f]{6}$/i.test(accent.trim()) ? '#' + accent.trim().replace(/^#/, '') : null
	);
	const previewName = $derived(
		displayName.trim() || (data.ownHost || colour || logo ? data.name : 'LabelKit')
	);
	function resetDraft() {
		displayName = '';
		accent = '';
		removeIcon = !!data.icon;
		files = new DataTransfer().files;
	}
	const reselectIcon = $derived(
		!files?.length &&
			!!form &&
			'iconUploadWasSelected' in form &&
			form.iconUploadWasSelected === true &&
			field !== 'icon'
	);
	// The values this form was loaded with. After a validation error, keep the original ones so a
	// change another owner made meanwhile is still caught.
	const seenDisplayName = $derived(
		form && 'seenDisplayName' in form ? form.seenDisplayName : (data.displayName ?? '')
	);
	const seenAccent = $derived(form && 'seenAccent' in form ? form.seenAccent : (data.accent ?? ''));
</script>

<svelte:head><title>Branding · {page.data.brand?.name ?? 'LabelKit'}</title></svelte:head>

<div class="container">
	<section class="stack">
		<div class="eyebrow"><span>{data.orgName}</span></div>
		<h1 class="title">Branding</h1>
		<p class="soft">
			Customise the portal for members of {data.name}{data.domain.active
				? ` and visitors to ${data.domain.active}`
				: ''}. Preview your changes before saving. Reset clears the name, colour and logo when you
			save. Your domain stays connected.
		</p>
	</section>

	{#if data.saved && !form}
		<div class="alert ok" role="status">Branding saved.</div>
	{/if}
	{#if error}
		<div id="branding-error" class="alert error" role="alert">{error}</div>
	{/if}

	<form
		method="POST"
		action="?/save"
		enctype="multipart/form-data"
		use:enhance={submit}
		class="stack"
	>
		<input type="hidden" name="orgId" value={data.orgId} />
		<section aria-label="Portal preview" class="preview row">
			{#if logo}<img
					src={logo}
					alt=""
					width="32"
					height="32"
					onerror={() => {
						invalidLogo = true;
					}}
				/>{/if}
			<strong>{previewName}</strong>
			<span style:background={colour ?? '#c6f432'} style:color={onAccent(colour ?? '#c6f432')}>
				Preview
			</span>
		</section>
		<input type="hidden" name="seenDisplayName" value={seenDisplayName} />
		<input type="hidden" name="seenAccent" value={seenAccent} />
		<Field.Field class="max-w-[480px]">
			<Field.Label for="display-name">Display name</Field.Label>
			<Input
				id="display-name"
				name="displayName"
				maxlength={60}
				placeholder={data.name}
				bind:value={displayName}
				{...invalid('displayName')}
			/>
			<Field.Description>Shown instead of “{data.name}”. At most 60 characters.</Field.Description>
		</Field.Field>

		<Field.Field class="max-w-[480px]">
			<Field.Label for="accent">Accent colour</Field.Label>
			<div class="row">
				<Input
					id="accent"
					name="accent"
					maxlength={7}
					placeholder="#c6f432"
					bind:value={accent}
					pattern={'#?[0-9a-fA-F]{6}'}
					title="A hex colour such as #c6f432"
					class="font-mono flex-1"
					{...invalid('accent')}
				/>
				{#if colour}
					<span class="swatch" style:background={colour} aria-hidden="true"></span>
				{/if}
			</div>
			<Field.Description>A hex colour, such as #c6f432.</Field.Description>
		</Field.Field>

		<Field.Field class="max-w-[480px]">
			<Field.Label for="icon">Portal logo and tab icon</Field.Label>
			{#if data.icon}
				<div class="row">
					<img src={data.icon} alt="Current tab icon" width="32" height="32" class="icon" />
					<span class="soft">Current icon</span>
				</div>
			{/if}
			<Input
				id="icon"
				name="icon"
				type="file"
				bind:files
				onchange={() => {
					removeIcon = false;
				}}
				accept="image/png"
				{...invalid('icon')}
			/>
			{#if invalidLogo && !removeIcon}<p role="alert">
					Choose a valid square PNG up to 32 KB.
				</p>{/if}
			{#if reselectIcon}
				<p class="alert" role="status">
					Your icon was not saved because of the error above. Select it again before saving.
				</p>
			{/if}
			<Field.Description>
				A square PNG, {data.iconMin} to {data.iconMax} px, up to 32 KB. Shown in the header and browser
				tab.
			</Field.Description>
			{#if data.icon}
				<Field.Field orientation="horizontal" class="w-fit">
					<Checkbox id="remove-icon" name="removeIcon" bind:checked={removeIcon} />
					<Field.Label for="remove-icon">Remove logo and tab icon</Field.Label>
				</Field.Field>
			{/if}
		</Field.Field>

		<div class="row">
			<Button type="submit" variant="primary">Save branding</Button>
			<Button type="button" onclick={resetDraft}>Reset to defaults</Button>
		</div>
	</form>

	{#if data.onboarding}
		<section class="stack">
			<h2 class="h2">Next, import your catalogue</h2>
			<p class="soft">
				Save any changes above before continuing. You can also keep the current branding and change
				it later.
			</p>
			<form method="POST" action="/onboarding">
				<input type="hidden" name="orgId" value={data.orgId} />
				<Button type="submit" variant="primary" name="next" value="import">
					Continue to import
				</Button>
			</form>
		</section>
	{/if}
	<section class="stack" aria-labelledby="domain-title">
		<h2 id="domain-title" class="h2">Your domain</h2>
		<p class="soft">
			Serve LabelKit for your label on a domain you own, such as catalogue.yourlabel.com. Your
			branding, sign-in and tab icon then appear there.
		</p>

		{#if form && 'domainActivated' in form}
			<div class="alert ok" role="status">
				{form.domainActivated} is set up. Its certificate can take a few minutes to issue.
			</div>
		{/if}
		{#if form && 'domainRemoved' in form}
			<div class="alert ok" role="status">Domain removed.</div>
		{/if}
		{#if domainError}
			<div id="domain-error" class="alert error" role="alert">{domainError}</div>
		{/if}

		{#if data.domain.active}
			<p>
				Live on <a href="https://{data.domain.active}">{data.domain.active}</a>.
			</p>
		{/if}

		{#if data.domain.pending && data.domain.dns}
			<div class="stack">
				<p>
					To set up <strong>{data.domain.pending}</strong>, add these records at your DNS provider,
					then check them below.
				</p>
				<div class="table-wrap">
					<table class="data">
						<thead><tr><th>Type</th><th>Name</th><th>Value</th></tr></thead>
						<tbody>
							<tr>
								<td>TXT</td>
								<td><code>{data.domain.dns.txtName}</code></td>
								<td><code>{data.domain.dns.txtValue}</code></td>
							</tr>
							{#if data.domain.dns.apex}
								<tr>
									<td>A</td>
									<td><code>{data.domain.pending}</code></td>
									<td><code>{data.domain.dns.apexA}</code></td>
								</tr>
							{:else}
								<tr>
									<td>CNAME</td>
									<td><code>{data.domain.pending}</code></td>
									<td><code>{data.domain.dns.cname}</code></td>
								</tr>
							{/if}
						</tbody>
					</table>
				</div>
				<p class="soft">
					The TXT record proves the domain is yours; the other record sends its visitors to
					LabelKit.
				</p>
				<div class="row">
					<form method="POST" action="?/verifyDomain">
						<Button type="submit" variant="primary">Check DNS and set up</Button>
					</form>
					<form method="POST" action="?/cancelDomain">
						<Button type="submit" variant="link">Cancel</Button>
					</form>
				</div>
			</div>
		{:else}
			<form method="POST" action="?/requestDomain" class="stack">
				<Field.Field class="max-w-[480px]">
					<Field.Label for="domain">
						{data.domain.active ? 'Move to another domain' : 'Domain'}
					</Field.Label>
					<Input
						id="domain"
						name="domain"
						placeholder="catalogue.yourlabel.com"
						value={domainInput}
						autocomplete="off"
						aria-invalid={domainError ? true : undefined}
						aria-describedby={domainError ? 'domain-error' : undefined}
					/>
				</Field.Field>
				<div><Button type="submit" variant="primary">Add domain</Button></div>
			</form>
		{/if}

		{#if data.domain.active && !data.domain.pending}
			<form method="POST" action="?/removeDomain">
				<Button type="submit" variant="link">Stop using {data.domain.active}</Button>
			</form>
		{/if}

		{#if data.domain.retired.length > 0}
			<div class="alert" role="status">
				<p>
					{data.domain.retired.join(', ')}
					{data.domain.retired.length === 1 ? 'is' : 'are'} no longer used by your label but
					{data.domain.retired.length === 1 ? 'is' : 'are'} still set up on LabelKit's hosting.
					{#if data.domain.provisioning}
						Removing {data.domain.retired.length === 1 ? 'it' : 'them'} failed last time.
					{:else}
						{data.domain.retired.length === 1 ? 'It' : 'They'} will be removed once domain setup is switched
						on for this site.
					{/if}
				</p>
				{#if data.domain.provisioning}
					<form method="POST" action="?/cleanUpDomains">
						<Button type="submit">Try again</Button>
					</form>
				{/if}
			</div>
		{/if}
	</section>
	<section class="stack" aria-labelledby="sender-title">
		<h2 id="sender-title" class="h2">Sign-in sender preview</h2>
		<p class="soft">
			This preview checks the address format only. It doesn’t verify the domain, activate a sender,
			save changes or send email. Your current sender stays the same.
		</p>
		<form method="POST" action="?/previewSender" class="stack" use:enhance={submit}>
			<input type="hidden" name="orgId" value={data.orgId} />
			<Field.Field class="max-w-[480px]">
				<Field.Label for="sender-domain">Sender domain</Field.Label>
				<Input
					id="sender-domain"
					name="senderDomain"
					placeholder="auth.yourlabel.com"
					required
					maxlength={253}
					value={form && 'senderPreview' in form ? form.senderPreview : ''}
					aria-invalid={form && 'senderError' in form ? true : undefined}
					aria-describedby="sender-result"
				/>
			</Field.Field>
			<div><Button type="submit">Preview address</Button></div>
			<div id="sender-result" role="status" class="wrap-anywhere">
				{#if form && 'senderError' in form}
					{form.senderError}
				{:else if form && 'senderPreview' in form}
					Preview only · no-reply@{form.senderPreview}
				{/if}
			</div>
		</form>
	</section>
	{#if data.senderSetup}
		{@const setup = data.senderSetup}
		<section class="stack wrap-anywhere" id="sender-setup" aria-labelledby="setup-title">
			<h2 class="h2" id="setup-title">Sign-in sender setup</h2>
			<p>
				{setup.active
					? 'Configured sender: no-reply@' + setup.active
					: 'No custom sender configured.'} Email delivery also depends on whether branded sign-in email
				is enabled for your label.
			</p>
			{#if form && 'setupError' in form}<p role="alert">{form.setupError}</p>{/if}
			{#if setup.active && !setup.managed}
				<p>Contact support to manage this sender.</p>
			{:else}
				<form class="stack" method="POST" action="?/changeSender">
					<input type="hidden" name="orgId" value={data.orgId} />
					<input type="hidden" name="revision" value={setup.revision ?? ''} />
					{#if setup.pending}
						<p>
							Requested domain <strong>{setup.pending}</strong>. Your current sender stays in place
							until verification succeeds.
						</p>
						{#if setup.expired || setup.phase === 'blocked'}
							<p>This request has expired or cannot be completed. Cancel it and start again.</p>
						{:else}
							<p>Add this TXT record within 48 hours and keep it until setup finishes.</p>
							<code>_labelkit-sender.{setup.pending}</code>
							<code>labelkit-sender={setup.challenge}</code>
							{#if setup.records.length}
								<p>
									Add these provider records for {setup.pending}. Check whether your DNS host adds
									the zone name automatically.
								</p>
								{#each setup.records as record (record)}
									<p>
										<strong>{record.type}</strong>
										{record.name}
										{record.priority === undefined ? '' : 'priority ' + record.priority}<br /><code>
											{record.value}
										</code>
									</p>
								{/each}
							{/if}
							{#if setup.phase === 'queued'}
								<p role="status">Verification queued. Reload to see progress.</p>
							{:else}
								{#if setup.phase === 'retry'}<p role="alert">
										Verification did not finish. Check your DNS records and retry.
									</p>{/if}
								<p>
									Once both checks pass, LabelKit activates this sender and retires your previous
									sending key.
								</p>
								<div>
									<Button type="submit" name="operation" value="check">Verify and activate</Button>
								</div>
							{/if}
						{/if}
						<div><Button type="submit" name="operation" value="cancel">Cancel request</Button></div>
					{:else}
						<Field.Field class="max-w-[480px]">
							<Field.Label for="setup-domain">Domain to verify</Field.Label>
							<Input
								id="setup-domain"
								name="senderDomain"
								maxlength={253}
								value={setup.active ?? ''}
								placeholder="auth.yourlabel.com"
							/>
						</Field.Field>
						{#if setup.active}<p>
								Verify the same domain again to rotate its key, or enter a new domain to replace it.
							</p>{/if}
						<div><Button type="submit" name="operation" value="start">Start DNS setup</Button></div>
					{/if}
					{#if setup.managed}
						<p>
							Removing this sender cancels pending requests and immediately restores the default
							branded sender. Key revocation runs separately.
						</p>
						<div>
							<Button type="submit" name="operation" value="remove" variant="link">
								Remove custom sender
							</Button>
						</div>
					{/if}
				</form>
			{/if}
		</section>
	{/if}
</div>

<style>
	.preview {
		border: var(--border-width) solid var(--line);
		background: var(--surface);
		padding: 1rem;
		max-width: 480px;
		overflow-wrap: anywhere;
	}
	.preview span {
		margin-left: auto;
		padding: 0.5rem;
		border: var(--border-width) solid var(--line);
		font-weight: 700;
	}
	.row {
		flex-wrap: wrap;
		display: flex;
		align-items: center;
		gap: 0.75rem;
	}
	.swatch {
		width: 1.75rem;
		height: 1.75rem;
		border-radius: 0.375rem;
		border: var(--border-width) solid var(--line);
		flex: none;
	}
	.icon {
		border-radius: 0.375rem;
		image-rendering: auto;
	}
</style>
