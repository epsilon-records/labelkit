<script lang="ts">
	// The app opens on sign-in. Once someone has signed in on this computer, it opens straight to
	// the catalogue, offline too.
	import { onMount } from 'svelte';
	import App from './App.svelte';
	import AuthScreen from './lib/AuthScreen.svelte';
	import { auth, type AuthState } from './lib/api';

	let state = $state<AuthState | null>(null);

	onMount(async () => {
		try {
			state = await auth.state();
		} catch {
			state = { signed_in: false, email: null, offline: false };
		}
	});

	async function signOut() {
		try {
			await auth.signOut();
		} finally {
			state = { signed_in: false, email: null, offline: false };
		}
	}
</script>

{#if state === null}
	<div class="starting" aria-busy="true"></div>
{:else if state.signed_in}
	<App account={state.email} offline={state.offline} onsignout={signOut} />
{:else}
	<AuthScreen onsignedin={(s) => (state = s)} />
{/if}

<style>
	.starting {
		height: 100vh;
		background: var(--bg);
	}
</style>
