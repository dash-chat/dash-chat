import type { QueryClient } from '@tanstack/svelte-query';
import { type UnlistenFn, listen } from '@tauri-apps/api/event';
import type { ChatId } from 'dash-chat-stores';

import { groupKeys } from './queries';

/** Read a group's info again whenever the backend says it changed. */
export function listenToGroupInfoEvents(
	queryClient: QueryClient,
): Promise<UnlistenFn> {
	return listen<ChatId>('dashchat://update/group-info', ({ payload: chatId }) =>
		queryClient.invalidateQueries({
			queryKey: groupKeys.info(chatId),
			exact: true,
		}),
	);
}
