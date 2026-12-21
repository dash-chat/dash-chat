import { queryOptions } from '@tanstack/svelte-query';
import type { AgentId, Profile } from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export const profileQueries = {
	all: () => ['profiles'] as const,
	profile: (agentId: AgentId) =>
		queryOptions({
			queryKey: [...profileQueries.all(), agentId] as const,
			queryFn: todoInvoke<Profile | null>(),
		}),
};
