<script lang="ts">
	import { Page } from 'konsta/svelte';
	import { m } from '$lib/paraglide/messages.js';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { lightSystemBars } from '$lib/actions/light-system-bars';

	let { onContinue }: { onContinue: () => void } = $props();
</script>

<Page
	class="flex flex-col font-[inherit] [&_*]:font-[inherit]"
	style="background: linear-gradient(180deg, #6E7BFF 0.96%, #38369A 68.27%)"
>
	<div
		class="flex flex-1 flex-col items-center justify-center gap-16 px-8 pb-24"
		use:lightSystemBars
	>
		<img src="/welcome-logo.svg" alt="" class="w-24" />
		<h1
			class="max-w-[16rem] text-center text-2xl font-bold leading-8 text-white"
			data-testid="welcome-title"
		>
			{m.welcomeTitle()}
		</h1>
	</div>

	<FixedActionButton
		wide
		colors={{
			fillBgIos: 'bg-white active:bg-white/90',
			fillBgMaterial: 'bg-white',
			fillTextIos: 'text-black',
			fillTextMaterial: 'text-black',
		}}
		onClick={onContinue}
		testId="welcome-continue-btn"
	>
		{m.welcomeContinue()}
	</FixedActionButton>
</Page>
