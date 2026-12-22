import { queryOptions } from '@tanstack/svelte-query';
import type { AgentId, DeviceId, Profile } from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export const meQueries = {
	all: ['me'] as const,
	agentId: () =>
		queryOptions({
			queryKey: [...meQueries.all, 'agentId'] as const,
			queryFn: todoInvoke<AgentId>(),
		}),
	deviceId: () =>
		queryOptions({
			queryKey: [...meQueries.all, 'deviceId'] as const,
			queryFn: todoInvoke<DeviceId>(),
		}),
	devices: () =>
		queryOptions({
			queryKey: [...meQueries.all, 'devices'] as const,
			queryFn: todoInvoke<DeviceId[]>(),
		}),
};

export const agentQueries = {
	all: ['agents'] as const,
	agent: (agentId: AgentId) => [...agentQueries.all, agentId] as const,
	profile: (agentId: AgentId) =>
		queryOptions({
			queryKey: [...agentQueries.agent(agentId), 'profile'] as const,
			queryFn: todoInvoke<Profile | null>(),
		}),
	devices: (agentId: AgentId) =>
		queryOptions({
			queryKey: [...agentQueries.agent(agentId), 'devices'] as const,
			queryFn: todoInvoke<DeviceId[]>(),
		}),
};
