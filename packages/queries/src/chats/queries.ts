import { infiniteQueryOptions, queryOptions } from '@tanstack/svelte-query';
import type {
	ChatId,
	ChatSummary,
	EntryId,
	MessageId,
	MessageState,
	ReadMarker,
	TimelineEntryReference,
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
		initialPageParam: null as TimelineEntryReference | null,
		// TanStack's "next" page is the next older one, as a chat scrolls up.
		getNextPageParam: page => page.from ?? undefined,
	});

export const entryQuery = <TEntry>(chat: ChatKeyPrefix, id: EntryId) =>
	queryOptions({
		queryKey: [...chat, 'entries', id] as const,
		queryFn: todoInvoke<TEntry>(),
	});

export const messageKeyPrefix = (chat: ChatKeyPrefix, id: MessageId) =>
	[...chat, 'messages', id] as const;

export const messageQuery = (chat: ChatKeyPrefix, id: MessageId) =>
	queryOptions({
		queryKey: messageKeyPrefix(chat, id),
		queryFn: todoInvoke<MessageState>(),
	});

export const versionQuery = (
	chat: ChatKeyPrefix,
	id: MessageId,
	version: VersionId,
) =>
	queryOptions({
		queryKey: [...messageKeyPrefix(chat, id), 'versions', version] as const,
		queryFn: todoInvoke<Version>(),
	});

export const versionsQuery = (chat: ChatKeyPrefix, id: MessageId) =>
	queryOptions({
		queryKey: [...messageKeyPrefix(chat, id), 'versions'] as const,
		queryFn: todoInvoke<VersionId[]>(),
	});

export const messageQueries = (chat: ChatKeyPrefix, id: MessageId) => ({
	key: messageKeyPrefix(chat, id),
	state: () => messageQuery(chat, id),
	version: (version: VersionId) => versionQuery(chat, id, version),
	versions: () => versionsQuery(chat, id),
});

export const readMarkersQuery = (chat: ChatKeyPrefix) =>
	queryOptions({
		queryKey: [...chat, 'readMarkers'] as const,
		queryFn: todoInvoke<ReadMarker[]>(),
	});
