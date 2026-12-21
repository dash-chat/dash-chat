import { queryOptions } from '@tanstack/svelte-query';
import type {
	ChatId,
	DeviceId,
	EntryId,
	GroupChatEntry,
	GroupInfo,
	Member,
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

export const groupChatQueries = {
	all: ['groupChats'] as const,
	list: () =>
		queryOptions({
			queryKey: groupChatQueries.all,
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
		messageQuery(groupChatQueries.chat(chatId), id),
	version: (chatId: ChatId, id: MessageId, version: VersionId) =>
		versionQuery(groupChatQueries.chat(chatId), id, version),
	readMarkers: (chatId: ChatId) =>
		readMarkersQuery(groupChatQueries.chat(chatId)),
	delivery: (chatId: ChatId, author: DeviceId) =>
		deliveryQuery(groupChatQueries.chat(chatId), author),
};
