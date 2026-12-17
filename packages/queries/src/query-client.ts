import { QueryClient } from '@tanstack/svelte-query';

import { listenToGroupInfoEvents } from './groups/events';

/** The cache of what the app reads from its backend, already hearing the
 * backend's events that keep it current. */
export async function createQueryClient(): Promise<QueryClient> {
	// The backend is on this device: a query has no network to wait for.
	const queryClient = new QueryClient({
		defaultOptions: {
			queries: { networkMode: 'always' },
			mutations: { networkMode: 'always' },
		},
	});
	await listenToGroupInfoEvents(queryClient);
	return queryClient;
}
