import { type QueryClient, mutationOptions } from '@tanstack/svelte-query';
import type { ChatId, GroupInfo } from 'dash-chat-types';

import { setGroupInfo } from './commands';
import { groupChatQueries } from './queries';

export const setGroupInfoMutation = (queryClient: QueryClient) =>
	mutationOptions({
		mutationFn: (input: { chatId: ChatId; info: GroupInfo }) =>
			setGroupInfo(input.chatId, input.info),
		onSuccess: (_set, { chatId }) =>
			queryClient.invalidateQueries({
				queryKey: groupChatQueries.info(chatId).queryKey,
				exact: true,
			}),
	});
