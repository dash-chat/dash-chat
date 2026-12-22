import { QueryClient } from '@tanstack/svelte-query';

export function createQueryClient(): QueryClient {
	// The backend is on this device: a query has no network to wait for, and
	// its events say when data changes, so data never goes stale on its own.
	return new QueryClient({
		defaultOptions: {
			queries: { networkMode: 'always', staleTime: Infinity },
			mutations: { networkMode: 'always' },
		},
	});
}
