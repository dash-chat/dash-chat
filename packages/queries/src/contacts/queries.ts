import { queryOptions } from '@tanstack/svelte-query';
import type {
	Contact,
	IncomingContactRequest,
	OutgoingContactRequest,
} from 'dash-chat-types';

import { todoInvoke } from '../todo-invoke';

export const contactQueries = {
	contacts: () =>
		queryOptions({
			queryKey: ['contacts'] as const,
			queryFn: todoInvoke<Contact[]>(),
		}),
};

export const contactRequestQueries = {
	all: () => ['contactRequests'] as const,
	incoming: () =>
		queryOptions({
			queryKey: [...contactRequestQueries.all(), 'incoming'] as const,
			queryFn: todoInvoke<IncomingContactRequest[]>(),
		}),
	outgoing: () =>
		queryOptions({
			queryKey: [...contactRequestQueries.all(), 'outgoing'] as const,
			queryFn: todoInvoke<OutgoingContactRequest[]>(),
		}),
};
