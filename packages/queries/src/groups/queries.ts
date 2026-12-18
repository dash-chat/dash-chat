import { queryOptions } from '@tanstack/svelte-query';
import type { ChatId, GroupInfo } from 'dash-chat-stores';

import { getGroupInfo } from './commands';

export const groupKeys = {
	info: (chatId: ChatId) => ['chats', chatId, 'info'] as const,
};

/** The group's name, description and image: empty for a group nobody has
 * named yet. */
export const groupInfoQuery = (chatId: ChatId) =>
	queryOptions({
		queryKey: groupKeys.info(chatId),
		queryFn: async (): Promise<GroupInfo> =>
			(await getGroupInfo(chatId)) ?? {
				name: '',
				description: undefined,
				image: undefined,
			},
	});
