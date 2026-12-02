<script lang="ts">
	import { Button, List, ListInput, useTheme } from 'konsta/svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import { isMobile } from '$lib/utils/environment';
	import { setContactEmail } from '$lib/utils/error-report';
	import { showToast } from '$lib/utils/toasts';
	import OnboardingStep from './OnboardingStep.svelte';

	let {
		contactEmail = $bindable(),
		onContinue,
		onTerms,
	}: {
		contactEmail: string;
		onContinue: () => void;
		onTerms: () => void;
	} = $props();

	const theme = $derived(useTheme());

	const trimmedEmail = $derived(contactEmail.trim());
	const emailInvalid = $derived(
		trimmedEmail !== '' && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(trimmedEmail),
	);

	let saving = $state(false);

	async function saveContactEmail() {
		saving = true;
		try {
			await setContactEmail(trimmedEmail === '' ? null : trimmedEmail);
		} catch (e) {
			showToast(m.errorUnexpected(), 'unexpected', e);
		}
		saving = false;
		// Optional, so failing to keep it must not keep anyone out of the app.
		onContinue();
	}
</script>

<OnboardingStep
	illustration="/onboarding-stay-connected.webp"
	title={m.stayConnectedTitle()}
	testId="stay-connected"
	continueDisabled={emailInvalid || saving}
	onContinue={saveContactEmail}
>
	<p class="px-4 text-center text-balance">{m.stayConnectedExplanation()}</p>

	<List
		inset={isWideScreen.value || theme === 'ios'}
		strongIos
		class={isMobile ? '!mt-4 !mb-0' : '!my-4'}
	>
		<ListInput
			type="email"
			inputmode="email"
			autocomplete="email"
			autocapitalize="off"
			label={m.contactEmailOptional()}
			placeholder={m.contactEmailPlaceholder()}
			value={contactEmail}
			onInput={e => (contactEmail = e.target.value)}
			clearButton={contactEmail !== ''}
			onClear={() => (contactEmail = '')}
			data-testid="stay-connected-email"
		></ListInput>
	</List>

	{#snippet aboveContinue()}
		<Button
			clear
			rounded
			large
			class="max-w-md font-normal"
			onClick={onTerms}
			data-testid="stay-connected-terms-link"
		>
			{m.termsAndPrivacyPolicy()}
		</Button>
	{/snippet}
</OnboardingStep>
