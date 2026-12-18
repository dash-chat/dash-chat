import { type QueryClient, mutationOptions } from '@tanstack/svelte-query';
import type { ChatId, GroupInfo } from 'dash-chat-stores';

import { setGroupInfo } from './commands';
import { groupKeys } from './queries';

export const setGroupInfoMutation = (queryClient: QueryClient) =>
	mutationOptions({
		mutationFn: (input: { chatId: ChatId; info: GroupInfo }) =>
			setGroupInfo(input.chatId, input.info),
		onSuccess: (_set, { chatId }) =>
			queryClient.invalidateQueries({
				queryKey: groupKeys.info(chatId),
				exact: true,
			}),
	});
