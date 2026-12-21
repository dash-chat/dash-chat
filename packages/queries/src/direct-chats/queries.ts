import { queryOptions } from '@tanstack/svelte-query';
import type {
	ChatId,
	DeviceId,
	DirectChatEntry,
	EntryId,
	MessageId,
	VersionId,
} from 'dash-chat-types';

import {
	deliveryQuery,
	entryQuery,
	messageQuery,
	readMarkersQuery,
	summaryQuery,
	timelineQuery,
	versionQuery,
} from '../chats/queries';
import { todoInvoke } from '../todo-invoke';

export const directChatQueries = {
	all: ['directChats'] as const,
	list: () =>
		queryOptions({
			queryKey: directChatQueries.all,
			queryFn: todoInvoke<ChatId[]>(),
		}),
	chat: (chatId: ChatId) => [...directChatQueries.all, chatId] as const,
	summary: (chatId: ChatId) => summaryQuery(directChatQueries.chat(chatId)),
	timeline: (chatId: ChatId) => timelineQuery(directChatQueries.chat(chatId)),
	entry: (chatId: ChatId, id: EntryId) =>
		entryQuery<DirectChatEntry>(directChatQueries.chat(chatId), id),
	message: (chatId: ChatId, id: MessageId) =>
		messageQuery(directChatQueries.chat(chatId), id),
	version: (chatId: ChatId, id: MessageId, version: VersionId) =>
		versionQuery(directChatQueries.chat(chatId), id, version),
	readMarkers: (chatId: ChatId) =>
		readMarkersQuery(directChatQueries.chat(chatId)),
	delivery: (chatId: ChatId, author: DeviceId) =>
		deliveryQuery(directChatQueries.chat(chatId), author),
};
