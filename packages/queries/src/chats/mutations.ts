import { type QueryClient, mutationOptions } from '@tanstack/svelte-query';
import type { ChatId, OutgoingMedia } from 'dash-chat-types';

import {
	deleteMessageForEveryone,
	deleteMessageForMe,
	editMessage,
	markMessagesAsRead,
	reactToMessage,
	sendMessage,
} from './commands';
import {
	chatKeys,
	forgetMessage,
	placeEntry,
	readAgain,
	setDeletedForEveryone,
	setReadMarker,
} from './queries';
import type { MessageId } from './types';

// Each mutation settles once what it changed is in the cache.

export const sendMessageMutation = (queryClient: QueryClient, chatId: ChatId) =>
	mutationOptions({
		mutationFn: (input: {
			message: string;
			media: OutgoingMedia | null;
			replyTo: MessageId | null;
		}) => sendMessage(chatId, input.message, input.media, input.replyTo),
		onSuccess: entry => placeEntry(queryClient, chatId, entry),
	});

export const editMessageMutation = (queryClient: QueryClient, chatId: ChatId) =>
	mutationOptions({
		mutationFn: (input: { id: MessageId; text: string }) =>
			editMessage(chatId, input.id, input.text),
		onSuccess: (_edit, { id }) =>
			readAgain(queryClient, chatKeys.message(chatId, id)),
	});

export const reactToMessageMutation = (
	queryClient: QueryClient,
	chatId: ChatId,
) =>
	mutationOptions({
		/** No `emoji` takes our reaction back. */
		mutationFn: (input: { id: MessageId; emoji: string | null }) =>
			reactToMessage(chatId, input.id, input.emoji),
		onSuccess: (_reaction, { id }) =>
			readAgain(queryClient, chatKeys.message(chatId, id)),
	});

export const deleteMessageForEveryoneMutation = (
	queryClient: QueryClient,
	chatId: ChatId,
) =>
	mutationOptions({
		mutationFn: (id: MessageId) => deleteMessageForEveryone(chatId, id),
		onSuccess: (_delete, id) => setDeletedForEveryone(queryClient, chatId, id),
	});

export const deleteMessageForMeMutation = (
	queryClient: QueryClient,
	chatId: ChatId,
) =>
	mutationOptions({
		mutationFn: (id: MessageId) => deleteMessageForMe(chatId, id),
		onSuccess: (_delete, id) => forgetMessage(queryClient, chatId, id),
	});

export const markMessagesAsReadMutation = (
	queryClient: QueryClient,
	chatId: ChatId,
) =>
	mutationOptions({
		mutationFn: (messages: MessageId[]) => markMessagesAsRead(chatId, messages),
		onSuccess: advanced =>
			advanced.forEach(marker => setReadMarker(queryClient, chatId, marker)),
	});
