import { queryOptions } from '@tanstack/svelte-query';
import type {
	ChatId,
	EntryId,
	GroupChatEntry,
	GroupInfo,
	Member,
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

export const groupChatQueries = {
	all: ['groupChats'] as const,
	list: () =>
		queryOptions({
			queryKey: [...groupChatQueries.all, 'list'] as const,
			queryFn: todoInvoke<ChatId[]>(),
		}),
	chat: (chatId: ChatId) => [...groupChatQueries.all, chatId] as const,
	info: (chatId: ChatId) =>
		queryOptions({
			queryKey: [...groupChatQueries.chat(chatId), 'info'] as const,
			queryFn: todoInvoke<GroupInfo>(),
		}),
	members: (chatId: ChatId) =>
		queryOptions({
			queryKey: [...groupChatQueries.chat(chatId), 'members'] as const,
			queryFn: todoInvoke<Member[]>(),
		}),
	summary: (chatId: ChatId) => summaryQuery(groupChatQueries.chat(chatId)),
	timeline: (chatId: ChatId) => timelineQuery(groupChatQueries.chat(chatId)),
	entry: (chatId: ChatId, id: EntryId) =>
		entryQuery<GroupChatEntry>(groupChatQueries.chat(chatId), id),
	message: (chatId: ChatId, id: MessageId) =>
		messageQueries(groupChatQueries.chat(chatId), id),
	readMarkers: (chatId: ChatId) =>
		readMarkersQuery(groupChatQueries.chat(chatId)),
};
