<script lang="ts">
	import errorBadgeSvg from '$lib/assets/error-badge.svg?raw';
	import type { HTMLAttributes } from 'svelte/elements';

	let { class: className, ...rest }: HTMLAttributes<HTMLSpanElement> = $props();
</script>

<span {...rest} class={['block *:size-full', className]} aria-hidden="true">
	{@html errorBadgeSvg}
</span>
