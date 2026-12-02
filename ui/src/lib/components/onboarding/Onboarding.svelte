<script lang="ts">
	import CreateProfile from '$lib/components/profiles/CreateProfile.svelte';
	import Eula from './Eula.svelte';
	import StayConnected from './StayConnected.svelte';
	import Welcome from './Welcome.svelte';
	import WorkInProgress from './WorkInProgress.svelte';

	// A deleted account's localStorage.clear() can be lost on Android, whose
	// WebView commits storage on a timer the exit outruns; a boot without a
	// profile is the only way here, so clearing again makes the wipe stick.
	localStorage.clear();

	let step = $state<
		'welcome' | 'work-in-progress' | 'stay-connected' | 'eula' | 'profile'
	>('welcome');
	let contactEmail = $state('');
</script>

{#if step === 'welcome'}
	<Welcome onContinue={() => (step = 'work-in-progress')} />
{:else if step === 'work-in-progress'}
	<WorkInProgress
		onBack={() => (step = 'welcome')}
		onContinue={() => (step = 'stay-connected')}
	/>
{:else if step === 'stay-connected'}
	<StayConnected
		bind:contactEmail
		onBack={() => (step = 'work-in-progress')}
		onContinue={() => (step = 'profile')}
		onTerms={() => (step = 'eula')}
	/>
{:else if step === 'eula'}
	<Eula onBack={() => (step = 'stay-connected')} />
{:else}
	<CreateProfile onBack={() => (step = 'stay-connected')} />
{/if}
