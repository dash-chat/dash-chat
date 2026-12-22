import { QueryClient } from '@tanstack/svelte-query';

export function createQueryClient(): QueryClient {
	// The backend is on this device: a query has no network to wait for.
	return new QueryClient({
		defaultOptions: {
			queries: { networkMode: 'always' },
			mutations: { networkMode: 'always' },
		},
	});
}
