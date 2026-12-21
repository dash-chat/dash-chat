import { queryOptions } from '@tanstack/svelte-query';
import type { Agents, Me } from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export const meQueries = {
	me: () =>
		queryOptions({ queryKey: ['me'] as const, queryFn: todoInvoke<Me>() }),
};

export const agentQueries = {
	agents: () =>
		queryOptions({
			queryKey: ['agents'] as const,
			queryFn: todoInvoke<Agents>(),
		}),
};
