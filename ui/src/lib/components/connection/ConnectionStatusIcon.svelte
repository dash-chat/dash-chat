<script lang="ts">
	import internetSvg from '$lib/assets/connection-status/internet.svg?raw';
	import internetPlusSvg from '$lib/assets/connection-status/internet-plus.svg?raw';
	import isolationSvg from '$lib/assets/connection-status/isolation.svg?raw';
	import localHubSvg from '$lib/assets/connection-status/local-hub.svg?raw';
	import localHubPlusSvg from '$lib/assets/connection-status/local-hub-plus.svg?raw';
	import p2pSvg from '$lib/assets/connection-status/p2p.svg?raw';
	import seekingSvg from '$lib/assets/connection-status/seeking.svg?raw';
	import ErrorBadge from '$lib/components/ErrorBadge.svelte';
	import type { ConnectionStatus } from './connection-status';

	let {
		status,
		withErrorBadge,
	}: { status: ConnectionStatus; withErrorBadge: boolean } = $props();

	function glyph(status: ConnectionStatus): string {
		switch (status.status) {
			case 'cloud':
				return status.hasAnotherRoute ? internetPlusSvg : internetSvg;
			case 'local':
				return status.hasAnotherRoute ? localHubPlusSvg : localHubSvg;
			case 'p2p':
				return p2pSvg;
			case 'disconnected':
				return isolationSvg;
			case 'pending':
				return seekingSvg;
		}
	}
</script>

<!-- The badge sits on the glyph's own coordinates, which don't mirror in RTL,
     so it is placed with physical offsets. The badge's mask clips at its
     element's edges, so that element reaches the 10px past the glyph's box
     that the seeking dots slide in from. -->
<span class="relative block size-6">
	<span
		class={[
			'absolute -inset-x-2.5 inset-y-0 block px-2.5 *:size-full',
			withErrorBadge &&
				'[mask-image:radial-gradient(circle_at_30px_23px,transparent_7.5px,black_7.5px)]',
		]}
	>
		{@html glyph(status)}
	</span>
	{#if withErrorBadge}
		<ErrorBadge
			class="absolute top-[17px] left-[14px] size-3"
			data-testid="connection-status-error-badge"
		/>
	{/if}
</span>
