import type { QueryClient } from '@tanstack/svelte-query';
import type { UnlistenFn } from '@tauri-apps/api/event';

import { listenToGroupInfoEvents } from './group-chats/events';

/** Keeps the cache current from the backend's events, until the returned
 * function is called. Each feature adds the listeners for its own queries. */
export function listenToBackendEvents(queryClient: QueryClient): () => void {
	const listening: Promise<UnlistenFn>[] = [
		listenToGroupInfoEvents(queryClient),
	];
	return () => {
		for (const unlisten of listening) unlisten.then(stop => stop());
	};
}
