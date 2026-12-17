import { useMyAgentId } from '$lib/stores/my-agent-id';
import { createMutation, useQueryClient } from '@tanstack/svelte-query';
import {
	type Message,
	type MessageId,
	deleteMessageForEveryoneMutation,
	deleteMessageForMeMutation,
	editMessageMutation,
	isLive,
	markMessagesAsReadMutation,
	reactToMessageMutation,
	sendMessageMutation,
} from 'dash-chat-queries';
import type { ChatId, MessagesStore, OutgoingMedia } from 'dash-chat-stores';
import { getContext, setContext } from 'svelte';

/** What the message components show of a chat that the query cache does not
 * hold yet. */
type StoreState = Pick<
	MessagesStore,
	'readOnly' | 'canDelete' | 'membersProfiles' | 'deviceNames'
>;

/** What the message components ask of the chat they are shown in. Each
 * action settles once the query cache holds what it changed. */
export interface MessagesContext extends StoreState {
	chatId: ChatId;
	/** Resolves to the id of the message. */
	sendMessage(input: {
		message: string;
		media: OutgoingMedia | null;
		replyTo?: Message | null;
	}): Promise<MessageId>;
	editMessage(message: Message, newText: string): Promise<void>;
	/** Sets our reaction to `emoji`, or takes it back if it is that already. */
	toggleReaction(message: Message, emoji: string): Promise<void>;
	deleteMessageForEveryone(message: Message): Promise<void>;
	deleteMessageForMe(message: Message): Promise<void>;
	/** Marks the messages as read, and with them every message before the
	 * newest of them. */
	markMessagesAsRead(messages: MessageId[]): Promise<void>;
}

const MESSAGES_CONTEXT = 'messages';

/** Give the component that calls this while it initialises, and the ones
 * under it, the messages of the chat `chatId` to act on. */
export function provideMessagesContext(
	chatId: ChatId,
	store: StoreState,
): MessagesContext {
	const queryClient = useQueryClient();
	const myAgentId = useMyAgentId();

	const send = createMutation(() => sendMessageMutation(queryClient, chatId));
	const edit = createMutation(() => editMessageMutation(queryClient, chatId));
	const react = createMutation(() =>
		reactToMessageMutation(queryClient, chatId),
	);
	const deleteForEveryone = createMutation(() =>
		deleteMessageForEveryoneMutation(queryClient, chatId),
	);
	const deleteForMe = createMutation(() =>
		deleteMessageForMeMutation(queryClient, chatId),
	);
	const markAsRead = createMutation(() =>
		markMessagesAsReadMutation(queryClient, chatId),
	);

	const context: MessagesContext = {
		chatId,
		readOnly: store.readOnly,
		canDelete: store.canDelete,
		membersProfiles: store.membersProfiles,
		deviceNames: store.deviceNames,
		sendMessage: async ({ message, media, replyTo }) => {
			const sent = await send.mutateAsync({
				message,
				media,
				replyTo: replyTo?.id ?? null,
			});
			return sent.id;
		},
		editMessage: ({ id }, text) => edit.mutateAsync({ id, text }),
		toggleReaction: async (message, emoji) => {
			if (!isLive(message)) return;
			const mine = message.reactions[myAgentId];
			await react.mutateAsync({
				id: message.id,
				emoji: mine === emoji ? null : emoji,
			});
		},
		deleteMessageForEveryone: ({ id }) => deleteForEveryone.mutateAsync(id),
		deleteMessageForMe: ({ id }) => deleteForMe.mutateAsync(id),
		markMessagesAsRead: async messages => {
			await markAsRead.mutateAsync(messages);
		},
	};
	setContext(MESSAGES_CONTEXT, context);
	return context;
}

export function getMessagesContext(): MessagesContext {
	return getContext(MESSAGES_CONTEXT);
}
