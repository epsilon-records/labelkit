<script lang="ts">
	// Sign in with an emailed code, or ask for an account (LabelKit is invite only, decision 0068).
	import { auth, type AuthState } from './api';

	type Props = { onsignedin: (s: AuthState) => void };
	let { onsignedin }: Props = $props();

	// Each step puts the cursor in its first field, which the screen is for (one form at a time).
	const focus = (node: HTMLInputElement) => node.focus();

	let tab = $state<'signin' | 'create'>('signin');
	let step = $state<'email' | 'code' | 'requested'>('email');
	let email = $state(localStorage.getItem('lastEmail') ?? '');
	let code = $state('');
	let name = $state('');
	let label = $state('');
	let busy = $state(false);
	// The address the code went to (or the request was made for), fixed when it was sent.
	let sentTo = $state('');
	let problem = $state('');
	let notice = $state('');

	function show(t: 'signin' | 'create') {
		tab = t;
		step = 'email';
		problem = notice = '';
	}

	async function attempt(f: () => Promise<void>) {
		busy = true;
		problem = '';
		try {
			await f();
		} catch (e) {
			problem = String(e);
		} finally {
			busy = false;
		}
	}

	const sendCode = (event?: SubmitEvent) => {
		event?.preventDefault();
		return attempt(async () => {
			const to = email.trim();
			await auth.sendCode(to);
			localStorage.setItem('lastEmail', to);
			sentTo = to;
			code = '';
			step = 'code';
			notice = `We sent a 6-digit code to ${to}. It's valid for an hour.`;
		});
	};

	// A new code goes to the same address as the first.
	const resend = () => {
		email = sentTo;
		return sendCode();
	};

	const verify = (event: SubmitEvent) => {
		event.preventDefault();
		return attempt(async () => onsignedin(await auth.verify(sentTo, code)));
	};

	const request = (event: SubmitEvent) => {
		event.preventDefault();
		return attempt(async () => {
			const to = email.trim();
			await auth.requestAccess(to, name, label);
			localStorage.setItem('lastEmail', to);
			sentTo = to;
			step = 'requested';
		});
	};
</script>

<main class="screen">
	<section class="card" aria-labelledby="auth-h">
		<div class="brand"><span class="mark" aria-hidden="true"></span>LabelKit</div>

		<div class="tabs" role="tablist" aria-label="Account">
			<button
				type="button"
				role="tab"
				disabled={busy}
				aria-selected={tab === 'signin'}
				class:on={tab === 'signin'}
				onclick={() => show('signin')}
			>
				Sign in
			</button>
			<button
				type="button"
				role="tab"
				disabled={busy}
				aria-selected={tab === 'create'}
				class:on={tab === 'create'}
				onclick={() => show('create')}
			>
				Create account
			</button>
		</div>

		{#if tab === 'signin'}
			{#if step === 'email'}
				<h1 id="auth-h">Sign in</h1>
				<p class="quiet">Enter your email and we'll send you a code. No password needed.</p>
				<form onsubmit={sendCode}>
					<label>
						Email <input
							disabled={busy}
							type="email"
							bind:value={email}
							autocomplete="email"
							required
							use:focus
						/>
					</label>
					<button class="btn primary" type="submit" disabled={busy}>
						{busy ? 'Sending…' : 'Send code'}
					</button>
				</form>
			{:else}
				<h1 id="auth-h">Check your email</h1>
				<p class="quiet">{notice}</p>
				<form onsubmit={verify}>
					<label>
						Code <input
							disabled={busy}
							class="code"
							bind:value={code}
							inputmode="numeric"
							autocomplete="one-time-code"
							maxlength="7"
							placeholder="123456"
							required
							use:focus
						/>
					</label>
					<button class="btn primary" type="submit" disabled={busy}>
						{busy ? 'Signing in…' : 'Sign in'}
					</button>
				</form>
				<div class="links">
					<button type="button" class="link" disabled={busy} onclick={resend}>
						Send a new code
					</button>
					<button type="button" class="link" disabled={busy} onclick={() => (step = 'email')}>
						Use another email
					</button>
				</div>
			{/if}
		{:else if step === 'requested'}
			<h1 id="auth-h">Request sent</h1>
			<p>
				Thanks. LabelKit is invite only for now. We'll review your request and email an invite to <strong>
					{email.trim()}
				</strong>. Once it arrives, come back here and sign in.
			</p>
			<button class="btn" type="button" onclick={() => show('signin')}>Back to sign in</button>
		{:else}
			<h1 id="auth-h">Create an account</h1>
			<p class="quiet">
				LabelKit is invite only for now. Tell us who you are and we'll send you an invite.
			</p>
			<form onsubmit={request}>
				<label>
					Your name <input
						disabled={busy}
						bind:value={name}
						autocomplete="name"
						maxlength="120"
						required
						use:focus
					/>
				</label>
				<label>
					Label <input
						disabled={busy}
						bind:value={label}
						autocomplete="organization"
						maxlength="120"
						required
					/>
				</label>
				<label>
					Email <input
						disabled={busy}
						type="email"
						bind:value={email}
						autocomplete="email"
						required
					/>
				</label>
				<button class="btn primary" type="submit" disabled={busy}>
					{busy ? 'Sending…' : 'Request access'}
				</button>
			</form>
		{/if}

		{#if problem}<p class="problem" role="alert">{problem}</p>{/if}
	</section>
</main>

<style>
	.screen {
		min-height: 100vh;
		display: grid;
		place-items: center;
		padding: var(--space-6);
		background: var(--bg);
	}
	.card {
		width: min(420px, 100%);
		display: grid;
		gap: var(--space-4);
		background: var(--surface);
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius);
		box-shadow: var(--shadow);
		padding: var(--space-6);
	}
	.brand {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		font-weight: var(--weight-heading);
		font-size: var(--step-1);
	}
	.mark {
		width: 20px;
		height: 20px;
		border-radius: 6px;
		background: var(--accent);
		border: var(--border-width) solid var(--line);
	}
	h1 {
		margin: 0;
		font-size: var(--step-3);
	}
	p {
		margin: 0;
	}
	.quiet {
		color: var(--muted);
	}
	.tabs {
		display: flex;
		border: var(--border-width) solid var(--line);
		border-radius: var(--radius-sm);
		overflow: hidden;
	}
	.tabs button {
		flex: 1;
		font: inherit;
		font-weight: var(--weight-heading);
		color: var(--text);
		background: var(--surface);
		border: 0;
		padding: var(--space-2);
		cursor: pointer;
	}
	.tabs button.on {
		background: var(--accent);
		color: var(--on-accent);
	}
	form {
		display: grid;
		gap: var(--space-3);
	}
	label {
		display: grid;
		gap: var(--space-1);
		font-size: var(--step--1);
		font-weight: var(--weight-heading);
	}
	.code {
		font-family: var(--font-mono);
		font-size: var(--step-2);
		letter-spacing: 0.3em;
	}
	.links {
		display: flex;
		justify-content: space-between;
	}
	.link {
		font: inherit;
		background: none;
		border: 0;
		padding: 0;
		color: var(--text);
		text-decoration: underline;
		cursor: pointer;
	}
	.problem {
		color: var(--danger);
		font-weight: var(--weight-heading);
	}
</style>
