import { queryOptions } from '@tanstack/svelte-query';
import type { Settings } from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export const settingsQueries = {
	settings: () =>
		queryOptions({
			queryKey: ['settings'] as const,
			queryFn: todoInvoke<Settings>(),
		}),
};
