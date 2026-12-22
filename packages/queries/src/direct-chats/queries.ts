import { queryOptions } from '@tanstack/svelte-query';
import type {
	ChatId,
	DirectChatEntry,
	EntryId,
	MessageId,
} from 'dash-chat-types';

import {
	entryQuery,
	messageQueries,
	readMarkersQuery,
	summaryQuery,
	timelineQuery,
} from '../chats/queries';
import { todoInvoke } from '../todo-invoke';

export const directChatQueries = {
	all: ['directChats'] as const,
	list: () =>
		queryOptions({
			queryKey: [...directChatQueries.all, 'list'] as const,
			queryFn: todoInvoke<ChatId[]>(),
		}),
	chat: (chatId: ChatId) => [...directChatQueries.all, chatId] as const,
	summary: (chatId: ChatId) => summaryQuery(directChatQueries.chat(chatId)),
	timeline: (chatId: ChatId) => timelineQuery(directChatQueries.chat(chatId)),
	entry: (chatId: ChatId, id: EntryId) =>
		entryQuery<DirectChatEntry>(directChatQueries.chat(chatId), id),
	message: (chatId: ChatId, id: MessageId) =>
		messageQueries(directChatQueries.chat(chatId), id),
	readMarkers: (chatId: ChatId) =>
		readMarkersQuery(directChatQueries.chat(chatId)),
};
