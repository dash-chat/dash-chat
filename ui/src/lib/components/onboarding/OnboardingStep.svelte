<script lang="ts">
	import type { Snippet } from 'svelte';
	import { Navbar, NavbarBackLink } from 'konsta/svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import ReverseScrollPage from '$lib/components/ReverseScrollPage.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { isMobile } from '$lib/utils/environment';

	interface Props {
		illustration: string;
		title: string;
		testId: string;
		continueDisabled?: boolean;
		onContinue: () => void;
		aboveContinue?: Snippet;
		children: Snippet;
	}

	let {
		illustration,
		title,
		testId,
		continueDisabled = false,
		onContinue,
		aboveContinue,
		children,
	}: Props = $props();
</script>

<!-- ReverseScrollPage fills its parent, which the mobile shell sizes for the
     chats; onboarding is outside that shell. -->
<div class="relative h-[calc(100vh-var(--keyboard-safe-bottom))]">
	<ReverseScrollPage>
		{#snippet navbar()}
			<Navbar transparent={true}>
				{#snippet left()}
					<NavbarBackLink
						onClick={() => history.back()}
						data-testid="{testId}-back"
					/>
				{/snippet}
			</Navbar>
		{/snippet}

		<div class="column">
			<div
				class="center-in-desktop column gap-2 p-2 {aboveContinue === undefined
					? 'pb-24'
					: isMobile
						? 'pb-34'
						: 'pb-40'}"
			>
				<!-- Sized before it loads, or the text below jumps down when it arrives. -->
				<img
					src={illustration}
					alt=""
					width="750"
					height="750"
					class="h-auto w-[245px] self-center pt-7 pb-4"
				/>
				<h1
					class="px-4 text-center font-[inherit] text-2xl font-semibold"
					data-testid="{testId}-title"
				>
					{title}
				</h1>
				{@render children()}
			</div>
		</div>
	</ReverseScrollPage>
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
