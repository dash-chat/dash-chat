<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Navbar, NavbarBackLink, Page } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { scrollToEndAboveKeyboard } from '$lib/actions/scroll-to-end-above-keyboard';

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

	let scroller: HTMLDivElement | null = $state(null);
</script>

<Page class="pb-keyboard-safe flex flex-col">
	<!-- Konsta only attaches its scroll listener on mount. -->
	{#if scroller}
		<Navbar scrollEl={scroller} transparent={true}>
			{#snippet left()}
				<NavbarBackLink onClick={onBack} data-testid="{testId}-back" />
			{/snippet}
		</Navbar>
	{/if}

	<div
		class="column min-h-0 flex-1 overflow-y-auto"
		bind:this={scroller}
		use:scrollToEndAboveKeyboard
	>
		<div
			class="center-in-desktop column gap-2 p-2 {aboveContinue === undefined
				? 'pb-24'
				: 'pb-40'}"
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
