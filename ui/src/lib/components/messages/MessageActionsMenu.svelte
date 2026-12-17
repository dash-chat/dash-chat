<script lang="ts">
	import type { Message } from 'dash-chat-queries';
	import {
		getMessagesContext,
		type MessagesContext,
	} from '$lib/messages/messages-context';
	import { m } from '$lib/paraglide/messages.js';
	import {
		mdiContentCopy,
		mdiDeleteOutline,
		mdiPencilOutline,
		mdiReply,
	} from '@mdi/js';
	import { List } from 'konsta/svelte';
	import { getContext } from 'svelte';
	import { type DeviceId } from 'dash-chat-stores';
	import { useReactivePromise } from '$lib/stores/use-signal';
	import { canCopyMessage, canEditMessage } from './message-helpers';
	import ListAction from '$lib/components/navigation/ListAction.svelte';
	import DeleteMessageDialog from './DeleteMessageDialog.svelte';

	interface Props {
		message: Message;
		myDeviceId: DeviceId;
		onEdit?: () => void;
		/** Start composing a reply to this message. */
		onReply?: () => void;
		onCopy: () => void;
		/** Called when the delete action is pressed, before the confirm dialog
		 * opens — the hosting popover/overlay closes itself here. */
		onDelete?: () => void;
		/** Names this mount. A desktop message hosts two of these menus at once —
		 * the hover toolbar's and the right-click one — so they need distinct
		 * ids for tests to resolve the one that is actually open. */
		testid?: string;
	}

	let {
		message,
		myDeviceId,
		onEdit,
		onReply,
		onCopy,
		onDelete,
		testid = 'message-actions-menu',
	}: Props = $props();

	const store = getMessagesContext();
	const readOnly = useReactivePromise(store.readOnly);
	const canDelete = useReactivePromise(store.canDelete);

	const canEdit = $derived(canEditMessage(message, myDeviceId));
	const canCopy = $derived(canCopyMessage(message));

	let confirmingDelete = $state(false);
</script>

<List nested data-testid={testid}>
	{#await $readOnly then readOnly}
		{#if !readOnly}
			{#if canEdit}
				<ListAction
					title={m.edit()}
					icon={mdiPencilOutline}
					onClick={() => onEdit?.()}
					data-testid="message-action-edit"
				/>
			{/if}
			{#if onReply}
				<ListAction
					title={m.reply()}
					icon={mdiReply}
					onClick={onReply}
					data-testid="message-action-reply"
				/>
			{/if}
		{/if}
	{/await}
	{#if canCopy}
		<ListAction
			title={m.menuCopy()}
			icon={mdiContentCopy}
			onClick={onCopy}
			data-testid="message-action-copy"
		/>
	{/if}
	{#await $canDelete then canDelete}
		{#if canDelete}
			<ListAction
				title={m.delete()}
				icon={mdiDeleteOutline}
				actionType="danger"
				onClick={() => {
					onDelete?.();
					confirmingDelete = true;
				}}
				data-testid="message-action-delete"
			/>
		{/if}
	{/await}
</List>

<DeleteMessageDialog {message} {myDeviceId} bind:opened={confirmingDelete} />
