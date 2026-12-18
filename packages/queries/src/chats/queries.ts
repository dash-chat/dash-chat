import {
	type InfiniteData,
	infiniteQueryOptions,
} from '@tanstack/svelte-query';
import type { ChatId, Hash } from 'dash-chat-stores';

import { type TimelinePage, getTimelinePage } from './commands';

export const chatKeys = {
	timeline: (chatId: ChatId) => ['chats', chatId, 'timeline'] as const,
};

const PAGE_SIZE = 20;

/** The part of a chat's timeline that is loaded. */
export interface LoadedTimeline {
	/** The loaded entries, oldest first. */
	hashes: Hash[];
	/** Whether the chat has nothing older than them. */
	reachesTheStart: boolean;
}

function loadedTimeline(
	data: InfiniteData<TimelinePage, Hash | null>,
): LoadedTimeline {
	const oldestFirst = [...data.pages].reverse();
	return {
		hashes: oldestFirst.flatMap(page => page.entries.map(entry => entry.hash)),
		reachesTheStart: oldestFirst[0]?.hasOlder !== true,
	};
}

/** The group chat's timeline, a page at a time from the newest. */
export const timelineQuery = (chatId: ChatId) =>
	infiniteQueryOptions({
		queryKey: chatKeys.timeline(chatId),
		initialPageParam: null as Hash | null,
		queryFn: ({ pageParam }) => getTimelinePage(chatId, pageParam, PAGE_SIZE),
		getNextPageParam: (page: TimelinePage) =>
			page.hasOlder ? page.entries[0].hash : undefined,
		select: loadedTimeline,
		// A chat opens on its newest page each time.
		gcTime: 0,
	});
