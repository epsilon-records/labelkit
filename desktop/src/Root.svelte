<script lang="ts">
	// The app opens on sign-in. Once someone has signed in on this computer, it opens straight to
	// the catalogue, offline too.
	import { onMount } from 'svelte';
	import App from './App.svelte';
	import AuthScreen from './lib/AuthScreen.svelte';
	import Updates from './lib/Updates.svelte';
	import { auth, type AuthState } from './lib/api';

	let state = $state<AuthState | null>(null);

	onMount(async () => {
		try {
			state = await auth.state();
		} catch {
			state = { signed_in: false, email: null, offline: false };
		}
	});

	// Shows the sign-in screen only once the stored session is gone; a failure reaches the caller.
	async function signOut() {
		await auth.signOut();
		state = { signed_in: false, email: null, offline: false };
	}
</script>

{#if state === null}
	<div class="starting" aria-busy="true"></div>
{:else if state.signed_in}
	<App account={state.email} offline={state.offline} onsignout={signOut} />
{:else}
	<AuthScreen onsignedin={(s) => (state = s)} />
{/if}
<Updates />

<style>
	.starting {
		height: 100vh;
		background: var(--bg);
	}
</style>
