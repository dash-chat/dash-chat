<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Navbar, NavbarBackLink, Page } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { useSignal } from '$lib/stores/use-signal';
	import { keyboard } from 'tauri-plugin-virtual-keyboard';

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

	// A phone screen has no room for the illustration, or for anything but
	// Continue above the keyboard, once the keyboard is up.
	const keyboardHeight = useSignal(() => keyboard.height.value);
	const keyboardOpen = $derived($keyboardHeight > 0);
</script>

<Page class="pb-keyboard-safe">
	<Navbar transparent={true}>
		{#snippet left()}
			<NavbarBackLink onClick={onBack} data-testid="{testId}-back" />
		{/snippet}
	</Navbar>

	<div class="column flex-1 overflow-y-auto">
		<div
			class="center-in-desktop column gap-2 p-2 {aboveContinue === undefined
				? 'pb-24'
				: 'pb-40'}"
		>
			{#if !keyboardOpen}
				<img
					src={illustration}
					alt=""
					class="w-[245px] self-center pt-7 pb-4"
				/>
			{/if}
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
		above={keyboardOpen ? undefined : aboveContinue}
		onClick={onContinue}
		disabled={continueDisabled}
		testId="{testId}-continue-btn"
	>
		{m.welcomeContinue()}
	</FixedActionButton>
</Page>
