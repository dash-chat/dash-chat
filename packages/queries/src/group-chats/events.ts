import type { QueryClient } from '@tanstack/svelte-query';
import { type UnlistenFn, listen } from '@tauri-apps/api/event';
import type { ChatId } from 'dash-chat-types';

import { groupChatQueries } from './queries';

/** Read a group's info again whenever the backend says it changed. */
export function listenToGroupInfoEvents(
	queryClient: QueryClient,
): Promise<UnlistenFn> {
	return listen<ChatId>('group-chats://info-changed', ({ payload: chatId }) =>
		queryClient.invalidateQueries({
			queryKey: groupChatQueries.info(chatId).queryKey,
			exact: true,
		}),
	);
}
