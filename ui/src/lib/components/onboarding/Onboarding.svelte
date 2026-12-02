<script lang="ts">
	import { onDestroy } from 'svelte';
	import { pushState } from '$app/navigation';
	import { page } from '$app/state';
	import CreateProfile from '$lib/components/profiles/CreateProfile.svelte';
	import Eula from './Eula.svelte';
	import StayConnected from './StayConnected.svelte';
	import Welcome from './Welcome.svelte';
	import WorkInProgress from './WorkInProgress.svelte';

	// A deleted account's localStorage.clear() can be lost on Android, whose
	// WebView commits storage on a timer the exit outruns; a boot without a
	// profile is the only way here, so clearing again makes the wipe stick.
	localStorage.clear();

	const step = $derived(page.state.onboardingStep ?? 'welcome');
	let contactEmail = $state('');
	const historyLengthBeforeOnboarding = history.length;

	function goTo(onboardingStep: App.PageState['onboardingStep']) {
		pushState('', { onboardingStep });
	}

	// Each step is a history entry so the system back steps through them; once
	// the profile exists they would be dead back presses in the app.
	onDestroy(() => {
		const stepsEntered = history.length - historyLengthBeforeOnboarding;
		if (stepsEntered > 0) history.go(-stepsEntered);
	});
</script>

<svelte:head>
	<link rel="preload" as="image" href="/onboarding-work-in-progress.webp" />
	<link rel="preload" as="image" href="/onboarding-stay-connected.webp" />
</svelte:head>

{#if step === 'welcome'}
	<Welcome onContinue={() => goTo('work-in-progress')} />
{:else if step === 'work-in-progress'}
	<WorkInProgress onContinue={() => goTo('stay-connected')} />
{:else if step === 'stay-connected'}
	<StayConnected
		bind:contactEmail
		onContinue={() => goTo('profile')}
		onTerms={() => goTo('eula')}
	/>
{:else if step === 'eula'}
	<Eula />
{:else}
	<CreateProfile />
{/if}
