import {
	type InfiniteData,
	type QueryClient,
	type QueryKey,
	infiniteQueryOptions,
	queryOptions,
} from '@tanstack/svelte-query';
import {
	type AgentId,
	type ChatId,
	type DeviceId,
	opReferenceKey,
} from 'dash-chat-types';

import {
	getDeliveryMarkers,
	getMessage,
	getReadMarkers,
	getTimelinePage,
	getVersion,
} from './commands';
import {
	type DeliveryMarkers,
	type Message,
	type MessageId,
	type ReadMarker,
	type SortKey,
	type TimelineEntry,
	type TimelinePage,
	type Version,
	type VersionId,
	isLive,
} from './types';

export const chatKeys = {
	all: ['chats'] as const,
	timeline: (chatId: ChatId) => ['chats', chatId, 'timeline'] as const,
	deliveryMarkers: (chatId: ChatId, author: DeviceId) =>
		['chats', chatId, 'deliveryMarkers', author] as const,
	readMarkers: (chatId: ChatId) => ['chats', chatId, 'readMarkers'] as const,
	messages: (chatId: ChatId) => ['chats', chatId, 'messages'] as const,
	message: (chatId: ChatId, id: MessageId) =>
		['chats', chatId, 'messages', opReferenceKey(id)] as const,
	version: (chatId: ChatId, id: MessageId, version: VersionId) =>
		[
			...chatKeys.message(chatId, id),
			'versions',
			opReferenceKey(version),
		] as const,
};

const PAGE_SIZE = 20;

type Pages = InfiniteData<TimelinePage, SortKey | null>;

function inOrder(data: Pages): TimelineEntry[] {
	return data.pages
		.flatMap(page => page.entries)
		.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}

/** The chat's timeline, as pages that tile it by sort key from the newest
 * entry back. */
export const timelineQuery = (chatId: ChatId) =>
	infiniteQueryOptions({
		queryKey: chatKeys.timeline(chatId),
		initialPageParam: null as SortKey | null,
		queryFn: ({ pageParam }) =>
			getTimelinePage(chatId, null, pageParam, PAGE_SIZE),
		getNextPageParam: (page: TimelinePage) => page.from ?? undefined,
		select: inOrder,
	});

/** A message as it is now, `null` if the chat does not have it. Reading it
 * also holds its current version. */
export const messageQuery = (chatId: ChatId, id: MessageId) =>
	queryOptions({
		queryKey: chatKeys.message(chatId, id),
		queryFn: async ({ client }) => {
			const message = await getMessage(chatId, id);
			if (message !== null && isLive(message)) {
				client.setQueryData<Version>(
					chatKeys.version(chatId, id, message.version),
					{ id: message.version, text: message.text },
				);
			}
			return message;
		},
		// Only an event makes a message stale: every change to the loaded pages
		// observes them all anew, which must not read them all again.
		staleTime: Infinity,
	});

export const versionQuery = (
	chatId: ChatId,
	id: MessageId,
	version: VersionId,
) =>
	queryOptions({
		queryKey: chatKeys.version(chatId, id, version),
		queryFn: () => getVersion(chatId, version),
		staleTime: Infinity,
	});

export const deliveryMarkersQuery = (chatId: ChatId, author: DeviceId) =>
	queryOptions({
		queryKey: chatKeys.deliveryMarkers(chatId, author),
		queryFn: async (): Promise<DeliveryMarkers> =>
			(await getDeliveryMarkers(chatId, author)) ?? {
				author,
				hub: null,
				delivered: null,
			},
	});

/** How far I have read into each author's messages in the chat. */
export const readMarkersQuery = (chatId: ChatId) =>
	queryOptions({
		queryKey: chatKeys.readMarkers(chatId),
		queryFn: () => getReadMarkers(chatId),
	});

function sameEntry(a: TimelineEntry, b: TimelineEntry): boolean {
	if (a.kind === 'message' && b.kind === 'message') {
		return opReferenceKey(a.id) === opReferenceKey(b.id);
	}
	return a.kind === 'other' && b.kind === 'other' && a.id === b.id;
}

function covers(page: TimelinePage, key: SortKey): boolean {
	return (
		(page.from === null || key >= page.from) &&
		(page.to === null || key < page.to)
	);
}

/** Put `entry` into the loaded page that covers its key, if one does. */
export function placeEntry(
	queryClient: QueryClient,
	chatId: ChatId,
	entry: TimelineEntry,
): void {
	queryClient.setQueryData<Pages>(chatKeys.timeline(chatId), data =>
		data === undefined
			? undefined
			: {
					...data,
					pages: data.pages.map(page =>
						covers(page, entry.key) &&
						!page.entries.some(placed => sameEntry(placed, entry))
							? { ...page, entries: [...page.entries, entry] }
							: page,
					),
				},
	);
}

export async function readAgain(
	queryClient: QueryClient,
	queryKey: QueryKey,
): Promise<void> {
	await queryClient.cancelQueries({ queryKey, exact: true });
	await queryClient.invalidateQueries({ queryKey, exact: true });
}

/** Read the loaded pages of every chat again. */
export async function readTimelinesAgain(
	queryClient: QueryClient,
): Promise<void> {
	await queryClient.invalidateQueries({
		queryKey: chatKeys.all,
		predicate: query => query.queryKey.at(-1) === 'timeline',
	});
}

function isMessageKey(queryKey: QueryKey): boolean {
	return queryKey.length === 4 && queryKey[2] === 'messages';
}

/** Read again every message of the chat the cache holds. Their versions
 * never change. */
export async function readMessagesAgain(
	queryClient: QueryClient,
	chatId: ChatId,
): Promise<void> {
	await queryClient.invalidateQueries({
		queryKey: chatKeys.messages(chatId),
		predicate: query => isMessageKey(query.queryKey),
	});
}

function setMessage(
	queryClient: QueryClient,
	chatId: ChatId,
	id: MessageId,
	change: (message: Message) => Message,
): void {
	queryClient.setQueryData<Message | null>(
		chatKeys.message(chatId, id),
		message => (message ? change(message) : message),
	);
}

/** No `emoji` takes the agent's reaction back. */
export function setReaction(
	queryClient: QueryClient,
	chatId: ChatId,
	id: MessageId,
	agent: AgentId,
	emoji: string | null,
): void {
	setMessage(queryClient, chatId, id, message => {
		if (!isLive(message)) return message;
		const { [agent]: _previous, ...others } = message.reactions;
		return {
			...message,
			reactions: emoji === null ? others : { ...others, [agent]: emoji },
		};
	});
}

export function setDeletedForEveryone(
	queryClient: QueryClient,
	chatId: ChatId,
	id: MessageId,
): void {
	setMessage(queryClient, chatId, id, ({ author, sentAt, replyTo }) => ({
		id,
		author,
		sentAt,
		replyTo,
		status: 'deletedForEveryone',
	}));
	// Its text is deleted with it.
	queryClient.removeQueries({
		queryKey: [...chatKeys.message(chatId, id), 'versions'],
	});
}

/** Take a message deleted for me out of the cache, with all that is held
 * under it. A reply to it says it is gone. */
export function forgetMessage(
	queryClient: QueryClient,
	chatId: ChatId,
	id: MessageId,
): void {
	const key = opReferenceKey(id);
	queryClient.setQueryData<Pages>(chatKeys.timeline(chatId), data =>
		data === undefined
			? undefined
			: {
					...data,
					pages: data.pages.map(page => ({
						...page,
						entries: page.entries.filter(
							entry =>
								entry.kind !== 'message' || opReferenceKey(entry.id) !== key,
						),
					})),
				},
	);
	queryClient.removeQueries({ queryKey: chatKeys.message(chatId, id) });
	void queryClient.invalidateQueries({
		queryKey: chatKeys.messages(chatId),
		predicate: query => {
			const reply = query.state.data as Message | null | undefined;
			return (
				isMessageKey(query.queryKey) &&
				!!reply?.replyTo &&
				opReferenceKey(reply.replyTo.message) === key
			);
		},
	});
}

export function setDeliveryMarkers(
	queryClient: QueryClient,
	chatId: ChatId,
	author: DeviceId,
	reached: Partial<Pick<DeliveryMarkers, 'hub' | 'delivered'>>,
): void {
	queryClient.setQueryData<DeliveryMarkers>(
		chatKeys.deliveryMarkers(chatId, author),
		delivery => ({
			author,
			hub: null,
			delivered: null,
			...delivery,
			...reached,
		}),
	);
}

export function setReadMarker(
	queryClient: QueryClient,
	chatId: ChatId,
	marker: ReadMarker,
): void {
	queryClient.setQueryData<ReadMarker[]>(
		chatKeys.readMarkers(chatId),
		markers => [
			...(markers ?? []).filter(({ author }) => author !== marker.author),
			marker,
		],
	);
}

/** Leave only the newest page loaded, for the chat to open on next time. */
export function forgetOlderPages(
	queryClient: QueryClient,
	chatId: ChatId,
): void {
	queryClient.setQueryData<Pages>(chatKeys.timeline(chatId), data =>
		data === undefined
			? undefined
			: {
					pages: data.pages.slice(0, 1),
					pageParams: data.pageParams.slice(0, 1),
				},
	);
}
