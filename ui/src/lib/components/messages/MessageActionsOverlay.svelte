<script lang="ts">
	import { type Message, isLive } from 'dash-chat-queries';
	import {
		getMessagesContext,
		type MessagesContext,
	} from '$lib/messages/messages-context';
	import { getContext } from 'svelte';
	import { type DeviceId } from 'dash-chat-stores';
	import { useReactivePromise } from '$lib/stores/use-signal';
	import SpotlightOverlay from '$lib/components/SpotlightOverlay.svelte';
	import QuickReactionBar from './QuickReactionBar.svelte';
	import MessageActionsMenu from './MessageActionsMenu.svelte';
	import ExpandedReactionsSheet from './ExpandedReactionsSheet.svelte';
	import { toggleReaction } from '$lib/utils/reactions';
	import { writeText } from '$lib/utils/clipboard';

	interface Props {
		message: Message;
		opened: boolean;
		/** The message bubble the overlay anchors to. */
		target: HTMLElement | undefined;
		myDeviceId: DeviceId;
		onEdit?: () => void;
		onReply?: () => void;
	}

	let {
		message,
		opened = $bindable(),
		target,
		myDeviceId,
		onEdit,
		onReply,
	}: Props = $props();

	const store = getMessagesContext();
	const readOnly = useReactivePromise(store.readOnly);

	let expanded = $state(false);

	function close() {
		opened = false;
		expanded = false;
	}

	// The spotlighted message is pinned inside the message list, which the
	// keyboard glide transforms, so it would drift as the search keyboard comes
	// and goes. Put it back and leave the sheet on its own, as in Signal.
	function releaseSpotlight() {
		opened = false;
	}

	function react(emoji: string) {
		toggleReaction(store, message, emoji);
		close();
	}

	function edit() {
		close();
		onEdit?.();
	}

	function reply() {
		close();
		onReply?.();
	}

	async function copy() {
		close();
		if (!isLive(message)) return;
		await writeText(message.text);
	}
</script>

{#snippet reactionBar()}
	<QuickReactionBar
		{message}
		onReact={react}
		onExpand={() => (expanded = true)}
	/>
{/snippet}

{#snippet actionsMenu()}
	<MessageActionsMenu
		{message}
		{myDeviceId}
		onEdit={edit}
		onReply={onReply ? reply : undefined}
		onCopy={copy}
		onDelete={close}
	/>
{/snippet}

{#await $readOnly then readOnly}
	<SpotlightOverlay
		{opened}
		{target}
		onClose={close}
		contentHidden={expanded}
		above={readOnly ? undefined : reactionBar}
		below={actionsMenu}
	/>
{/await}

{#if opened || expanded}
	<ExpandedReactionsSheet
		{message}
		opened={expanded}
		onReact={react}
		onClose={close}
		backdrop={!opened}
		onSearchFocus={releaseSpotlight}
	/>
{/if}
