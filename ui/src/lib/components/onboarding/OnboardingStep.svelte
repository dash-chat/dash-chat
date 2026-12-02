<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Navbar, NavbarBackLink, Page } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import FormAboveKeyboard from '$lib/components/FormAboveKeyboard.svelte';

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

	let scrolledUnder = $state(false);
</script>

<Page class="pb-keyboard-safe flex flex-col">
	<Navbar transparent={!scrolledUnder}>
		{#snippet left()}
			<NavbarBackLink onClick={onBack} data-testid="{testId}-back" />
		{/snippet}
	</Navbar>

	<FormAboveKeyboard bind:scrolledUnder>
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
	</FormAboveKeyboard>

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
