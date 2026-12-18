import {
	type InfiniteData,
	infiniteQueryOptions,
} from '@tanstack/svelte-query';
import type { ChatId } from 'dash-chat-stores';

import { type TimelinePage, getTimelinePage } from './commands';

export const chatKeys = {
	timeline: (chatId: ChatId) => ['chats', chatId, 'timeline'] as const,
};

const PAGE_SIZE = 20;

/** When the oldest of the loaded entries was written, in milliseconds since
 * the UNIX epoch: 0 once the chat has none older. */
function loadedFrom(data: InfiniteData<TimelinePage, number | null>): number {
	const oldestPage = data.pages.at(-1);
	if (oldestPage === undefined || !oldestPage.hasOlder) return 0;
	return oldestPage.entries[0].timestamp;
}

/** How far back the group chat's timeline is loaded, a page at a time from
 * the newest. */
export const timelineQuery = (chatId: ChatId) =>
	infiniteQueryOptions({
		queryKey: chatKeys.timeline(chatId),
		initialPageParam: null as number | null,
		queryFn: ({ pageParam }) => getTimelinePage(chatId, pageParam, PAGE_SIZE),
		getNextPageParam: (page: TimelinePage) =>
			page.hasOlder ? page.entries[0].timestamp : undefined,
		select: loadedFrom,
		// A chat opens on its newest page each time.
		gcTime: 0,
	});
