import { type QueryClient, mutationOptions } from '@tanstack/svelte-query';

import { readTimelinesAgain } from '../chats/queries';
import { blockContact, reportContact, unblockContact } from './commands';

// Blocking, unblocking and reporting a contact each add an entry to our
// direct chat with them: each mutation settles once the loaded timelines are
// read again.

export const blockContactMutation = (queryClient: QueryClient) =>
	mutationOptions({
		mutationFn: blockContact,
		onSuccess: () => readTimelinesAgain(queryClient),
	});

export const unblockContactMutation = (queryClient: QueryClient) =>
	mutationOptions({
		mutationFn: unblockContact,
		onSuccess: () => readTimelinesAgain(queryClient),
	});

export const reportContactMutation = (queryClient: QueryClient) =>
	mutationOptions({
		mutationFn: reportContact,
		onSuccess: () => readTimelinesAgain(queryClient),
	});
