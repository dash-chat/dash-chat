import { infiniteQueryOptions, queryOptions } from '@tanstack/svelte-query';
import type {
	ChatEntryReference,
	ChatId,
	ChatSummary,
	DeliveryMarkers,
	DeviceId,
	EntryId,
	MessageId,
	MessageState,
	ReadMarker,
	TimelinePage,
	Version,
	VersionId,
} from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export type ChatKeyPrefix = readonly ['directChats' | 'groupChats', ChatId];

export const summaryQuery = (chat: ChatKeyPrefix) =>
	queryOptions({
		queryKey: [...chat, 'summary'] as const,
		queryFn: todoInvoke<ChatSummary>(),
	});

export const timelineQuery = (chat: ChatKeyPrefix) =>
	infiniteQueryOptions({
		queryKey: [...chat, 'timeline'] as const,
		queryFn: todoInvoke<TimelinePage>(),
		initialPageParam: null as ChatEntryReference | null,
		getNextPageParam: page => page.from ?? undefined,
	});

export const entryQuery = <TEntry>(chat: ChatKeyPrefix, id: EntryId) =>
	queryOptions({
		queryKey: [...chat, 'entries', id] as const,
		queryFn: todoInvoke<TEntry>(),
		staleTime: Infinity, // entries never change
	});

export const messageQuery = (chat: ChatKeyPrefix, id: MessageId) =>
	queryOptions({
		queryKey: [...chat, 'messages', id] as const,
		queryFn: todoInvoke<MessageState>(),
	});

export const versionQuery = (
	chat: ChatKeyPrefix,
	id: MessageId,
	version: VersionId,
) =>
	queryOptions({
		queryKey: [...chat, 'messages', id, 'versions', version] as const,
		queryFn: todoInvoke<Version>(),
		staleTime: Infinity, // versions never change
	});

export const readMarkersQuery = (chat: ChatKeyPrefix) =>
	queryOptions({
		queryKey: [...chat, 'readMarkers'] as const,
		queryFn: todoInvoke<ReadMarker[]>(),
	});

export const deliveryQuery = (chat: ChatKeyPrefix, author: DeviceId) =>
	queryOptions({
		queryKey: [...chat, 'delivery', author] as const,
		queryFn: todoInvoke<DeliveryMarkers>(),
	});
