<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Navbar, NavbarBackLink, Page } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { renderAboveKeyboard } from '$lib/utils/virtual-keyboard/render-above-keyboard';

	interface Props {
		illustration: string;
		title: string;
		testId: string;
		continueDisabled?: boolean;
		onBack: () => void;
		onContinue: () => void;
		aboveContinue?: Snippet;
		children: Snippet;
	}

	let {
		illustration,
		title,
		testId,
		continueDisabled = false,
		onBack,
		onContinue,
		aboveContinue,
		children,
	}: Props = $props();
</script>

<Page class="pb-keyboard-safe flex flex-col !overflow-hidden">
	<Navbar transparent={true}>
		{#snippet left()}
			<NavbarBackLink onClick={onBack} data-testid="{testId}-back" />
		{/snippet}
	</Navbar>

	<!-- Bottom-aligned, so the keyboard taking room from below moves the form
	     up by layout, which is what lets it glide like the button. -->
	<div class="flex min-h-0 flex-1 flex-col justify-end overflow-hidden">
		<div
			class="center-in-desktop column min-h-full w-full shrink-0 gap-2 p-2 {aboveContinue ===
			undefined
				? 'pb-24'
				: 'pb-40'}"
			use:renderAboveKeyboard
		>
			<img src={illustration} alt="" class="w-[245px] self-center pt-7 pb-4" />
			<h1
				class="px-4 text-center font-[inherit] text-2xl font-semibold"
				data-testid="{testId}-title"
			>
				{title}
			</h1>
			{@render children()}
		</div>
	</div>

	<FixedActionButton
		wide
		above={aboveContinue}
		onClick={onContinue}
		disabled={continueDisabled}
		testId="{testId}-continue-btn"
	>
		{m.welcomeContinue()}
	</FixedActionButton>
</Page>
