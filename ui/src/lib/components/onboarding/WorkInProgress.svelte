<script lang="ts">
	import { m } from '$lib/paraglide/messages.js';
	import OnboardingStep from './OnboardingStep.svelte';

	let { onBack, onContinue }: { onBack: () => void; onContinue: () => void } =
		$props();
</script>

<OnboardingStep
	illustration="/onboarding-work-in-progress.webp"
	title={m.workInProgressTitle()}
	testId="work-in-progress"
	{onBack}
	{onContinue}
>
	<p class="px-4 text-center text-balance">{m.workInProgressExplanation()}</p>
	<p class="px-4 pt-4 text-center text-balance">
		{m.workInProgressFeedbackMatters()}
	</p>
</OnboardingStep>
