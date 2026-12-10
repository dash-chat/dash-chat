<script lang="ts">
	import { page } from '$app/state';
	import KeepAliveScope from '$lib/stores/KeepAliveScope.svelte';
	import type { ChatId } from 'dash-chat-stores';
	import { setContext } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';

	let { children } = $props();

	// A chat opened under the placeholder id of its contact request moves to
	// the id of its space once the request is accepted. The page that was
	// opened stays mounted through that move, so what is being typed survives.
	const openedAs = new SvelteMap<ChatId, ChatId>();
	setContext('settled-chats', openedAs);
</script>

{#key openedAs.get(page.params.chatId!) ?? page.params.chatId}
	<KeepAliveScope>
		{@render children()}
	</KeepAliveScope>
{/key}
