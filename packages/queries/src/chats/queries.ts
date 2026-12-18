import {
	type InfiniteData,
	infiniteQueryOptions,
} from '@tanstack/svelte-query';
import type { ChatId } from 'dash-chat-stores';

import { type MessagePage, getMessagePage } from './commands';

export const chatKeys = {
	messagePages: (chatId: ChatId) => ['chats', chatId, 'messagePages'] as const,
};

const PAGE_SIZE = 20;

/** When the oldest of the loaded messages was written, in milliseconds since
 * the UNIX epoch: 0 once the chat has none older. */
function loadedFrom(data: InfiniteData<MessagePage, number | null>): number {
	const oldestPage = data.pages.at(-1);
	if (oldestPage === undefined || !oldestPage.hasOlder) return 0;
	return oldestPage.messages[0].timestamp;
}

/** How far back the group chat's messages are loaded, a page at a time from
 * the newest. */
export const messagePagesQuery = (chatId: ChatId) =>
	infiniteQueryOptions({
		queryKey: chatKeys.messagePages(chatId),
		initialPageParam: null as number | null,
		queryFn: ({ pageParam }) => getMessagePage(chatId, pageParam, PAGE_SIZE),
		getNextPageParam: (page: MessagePage) =>
			page.hasOlder ? page.messages[0].timestamp : undefined,
		select: loadedFrom,
		// A chat opens on its newest page each time.
		gcTime: 0,
	});
