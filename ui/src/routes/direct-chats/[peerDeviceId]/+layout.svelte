<script lang="ts">
	import { page } from '$app/state';
	import KeepAliveScope from '$lib/stores/KeepAliveScope.svelte';

	let { children } = $props();
</script>

{#key page.params.peerDeviceId}
	<KeepAliveScope>
		{@render children()}
	</KeepAliveScope>
{/key}
