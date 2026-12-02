<script lang="ts">
	import { Button, Preloader } from 'konsta/svelte';
	import type { Snippet } from 'svelte';
	import { renderAboveKeyboard } from '$lib/utils/virtual-keyboard/render-above-keyboard';

	interface Props {
		onClick: () => void;
		disabled?: boolean;
		loading?: boolean;
		tonal?: boolean;
		/** Spans the screen, as the one action of a page with nothing else to do. */
		wide?: boolean;
		colors?: {
			fillBgIos?: string;
			fillBgMaterial?: string;
			fillTextIos?: string;
			fillTextMaterial?: string;
		};
		testId?: string;
		above?: Snippet;
		children: Snippet;
	}

	let {
		onClick,
		disabled = false,
		loading = false,
		tonal = false,
		wide = false,
		colors,
		testId,
		above,
		children,
	}: Props = $props();
</script>

<!-- Viewport-fixed, so a padded ancestor can't lift it above the keyboard. -->
<div
	class="fixed z-30 {wide
		? 'inset-x-4 bottom-[calc(var(--keyboard-safe-bottom,0px)+1.5rem)] flex flex-col items-center gap-2'
		: 'end-4 bottom-[calc(var(--keyboard-safe-bottom,0px)+1rem)]'}"
	use:renderAboveKeyboard
>
	{@render above?.()}
	<Button
		rounded
		inline={!wide}
		large={wide}
		class={wide ? 'max-w-md' : ''}
		{tonal}
		{colors}
		disabled={disabled || loading}
		{onClick}
		data-testid={testId}
	>
		{@render children()}
		{#if loading}
			<Preloader
				class="ms-2 h-4 w-4"
				colors={{ iconIos: 'text-current', iconMaterial: 'text-current' }}
			/>
		{/if}
	</Button>
</div>
