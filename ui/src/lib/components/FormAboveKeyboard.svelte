<script lang="ts">
	import type { Snippet } from 'svelte';
	import { renderAboveKeyboard } from '$lib/utils/virtual-keyboard/render-above-keyboard';

	let {
		scrolledUnder = $bindable(false),
		children,
	}: { scrolledUnder?: boolean; children: Snippet } = $props();

	let height = $state(0);
	let formHeight = $state(0);
	let scrollTop = $state(0);

	$effect(() => {
		scrolledUnder = formHeight - height + scrollTop > 0;
	});
</script>

<!-- Reversed, so the end of the form holds its place above the keyboard as
     the area gets shorter, and the form glides there like the action button. -->
<div
	class="flex min-h-0 flex-1 flex-col-reverse overflow-y-auto [overflow-anchor:none]"
	bind:clientHeight={height}
	onscroll={e => (scrollTop = e.currentTarget.scrollTop)}
>
	<div class="flex-[1_0_auto]"></div>
	<div class="flex-none" bind:clientHeight={formHeight} use:renderAboveKeyboard>
		{@render children()}
	</div>
</div>
