<script lang="ts">
	import {
		type DeliveryStatus,
		type Message,
		type MessageId,
		isLive,
	} from 'dash-chat-queries';
	import {
		getMessagesContext,
		type MessagesContext,
	} from '$lib/messages/messages-context';
	import { Card } from 'konsta/svelte';
	import { type DeviceId } from 'dash-chat-stores';
	import { type MessagePosition } from './message-helpers';
	import MessageContent from './MessageContent.svelte';
	import DeletedMessage from './DeletedMessage.svelte';
	import MessageTimestamp from './MessageTimestamp.svelte';
	import EditedIndicator from './EditedIndicator.svelte';
	import Reactions from './Reactions.svelte';
	import MessageActionsOverlay from './MessageActionsOverlay.svelte';
	import MessageContextMenu from './MessageContextMenu.svelte';
	import MessageHoverToolbar from './MessageHoverToolbar.svelte';
	import SwipeToReply from './SwipeToReply.svelte';
	import MessageStatusIndicator from '$lib/components/messages/MessageStatusIndicator.svelte';
	import { isMobile } from '$lib/utils/environment';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { getContext } from 'svelte';
	import { longpress } from '$lib/actions/longpress';
	import { toggleReaction } from '$lib/utils/reactions';

	let {
		message,
		position,
		myDeviceId,
		searchQuery,
		delivery,
		showDeliveryStatus = false,
		readOnly,
		onEdit,
		onReply,
		onNavigateToMessage,
	}: {
		message: Message;
		position: MessagePosition;
		myDeviceId: DeviceId;
		searchQuery: string;
		/** How far the message has got. */
		delivery: DeliveryStatus | undefined;
		/** Whether to render the message's delivery status indicator — see
		 * `endsDeliveryStatusRun`. */
		showDeliveryStatus?: boolean;
		readOnly: boolean;
		onEdit?: () => void;
		onReply?: () => void;
		onNavigateToMessage?: (id: MessageId) => void;
	} = $props();

	const isLast = $derived(position === 'last' || position === 'single');
	const deleted = $derived(!isLive(message));

	const reactions = $derived(isLive(message) ? message.reactions : {});
	const edited = $derived(message.status === 'edited');

	const store = getMessagesContext();

	let reactionsOpened = $state(false);
	// Most of each row's DOM, so only mounted once the bubble is pressed; a
	// finger resting on it mounts it early, so the long-press opens it animated.
	let actionsMounted = $state(false);
	let messageEl = $state<HTMLElement>();
	let contextMenuPoint = $state<{ x: number; y: number }>();

	function onLongPress(e: MouseEvent | TouchEvent) {
		actionsMounted = true;
		if (isMobile) {
			reactionsOpened = true;
		} else if (e instanceof MouseEvent) {
			contextMenuPoint = { x: e.clientX, y: e.clientY };
		}
	}
</script>

{#snippet metadata()}
	<span class="flex items-center gap-1 opacity-80">
		{#if edited}
			<EditedIndicator />
		{/if}
		{#if isLast}
			<MessageTimestamp timestamp={message.sentAt} />
		{/if}
		{#if showDeliveryStatus && delivery}
			<MessageStatusIndicator
				status={delivery === 'hub' ? 'mailbox' : delivery}
				timestamp={message.sentAt}
			/>
		{/if}
	</span>
{/snippet}

{#snippet bubble()}
	<div
		bind:this={messageEl}
		class={[
			'relative',
			isMobile && !isWideScreen.value
				? 'max-w-[calc(100%-2rem)]'
				: 'max-w-[85%]',
		]}
	>
		{#if !isMobile && isLive(message)}
			<MessageHoverToolbar {message} {myDeviceId} {onEdit} {onReply} reverse />
		{/if}
		{#if deleted}
			<DeletedMessage {message} {position} {myDeviceId} />
		{:else}
			<Card
				contentWrapPadding="px-2 py-(--message-padding-y)"
				colors={{
					bgIos: 'bg-brand-primary',
					bgMaterial: 'bg-brand-primary',
					textIos: 'text-white',
					textMaterial: 'text-white',
				}}
				class={`message outgoing-message ${position}-message`}
			>
				<MessageContent
					{message}
					{searchQuery}
					senderName={m.you()}
					mine
					{onNavigateToMessage}
					metadata={isLast || edited || showDeliveryStatus
						? metadata
						: undefined}
				/>
			</Card>
		{/if}
		{#if Object.keys(reactions).length > 0}
			<div class="relative z-10 flex -mt-1.5 mb-0.5 px-1">
				<Reactions
					{reactions}
					onToggleReaction={emoji => toggleReaction(store, message, emoji)}
					onSheetOpen={() => (reactionsOpened = false)}
				/>
			</div>
		{/if}
	</div>
{/snippet}

{#snippet row()}
	<div
		class="group flex justify-end"
		data-testid="message-from-me"
		use:longpress={{
			onLongPress,
			onPressStart: () => (actionsMounted = true),
		}}
	>
		{@render bubble()}
	</div>
{/snippet}

{#if deleted}
	<div class="group flex justify-end">{@render bubble()}</div>
{:else if isMobile}
	<SwipeToReply {readOnly} {onReply} target={messageEl}
		>{@render row()}</SwipeToReply
	>
{:else}
	{@render row()}
{/if}
{#if actionsMounted}
	{#if isMobile}
		<MessageActionsOverlay
			{message}
			{myDeviceId}
			{onEdit}
			{onReply}
			bind:opened={reactionsOpened}
			target={messageEl}
		/>
	{:else}
		<MessageContextMenu
			{message}
			{myDeviceId}
			{onEdit}
			{onReply}
			bind:point={contextMenuPoint}
		/>
	{/if}
{/if}
