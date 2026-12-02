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

	const HISTORY_ENTRIES_BEHIND: Record<
		NonNullable<App.PageState['onboardingStep']> | 'welcome',
		number
	> = {
		welcome: 0,
		'work-in-progress': 1,
		'stay-connected': 2,
		eula: 3,
		profile: 3,
	};

	const step = $derived(page.state.onboardingStep ?? 'welcome');
	let contactEmail = $state('');

	function goTo(onboardingStep: App.PageState['onboardingStep']) {
		pushState('', { onboardingStep });
	}

	// Each step is a history entry so the system back steps through them; once
	// the profile exists they would be dead back presses in the app.
	onDestroy(() => {
		if (HISTORY_ENTRIES_BEHIND[step] > 0) {
			history.go(-HISTORY_ENTRIES_BEHIND[step]);
		}
	});
</script>

<svelte:head>
	<link rel="preload" as="image" href="/onboarding-work-in-progress.webp" />
	<link rel="preload" as="image" href="/onboarding-stay-connected.webp" />
</svelte:head>

{#if step === 'welcome'}
	<Welcome onContinue={() => goTo('work-in-progress')} />
{:else if step === 'work-in-progress'}
	<WorkInProgress
		onBack={() => history.back()}
		onContinue={() => goTo('stay-connected')}
	/>
{:else if step === 'stay-connected'}
	<StayConnected
		bind:contactEmail
		onBack={() => history.back()}
		onContinue={() => goTo('profile')}
		onTerms={() => goTo('eula')}
	/>
{:else if step === 'eula'}
	<Eula onBack={() => history.back()} />
{:else}
	<CreateProfile onBack={() => history.back()} />
{/if}
