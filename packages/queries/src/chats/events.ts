import type { QueryClient } from '@tanstack/svelte-query';
import { listen } from '@tauri-apps/api/event';
import type { AgentId, ChatId, DeviceId } from 'dash-chat-types';

import {
	chatKeys,
	forgetMessage,
	placeEntry,
	readAgain,
	readMessagesAgain,
	setDeletedForEveryone,
	setDeliveryMarkers,
	setReaction,
	setReadMarker,
} from './queries';
import type { MessageId, TimelineEntry } from './types';

/** What a system event says about a chat's messages, by the event's type. */
interface ChatEvents {
	MessageCreated: { entry: TimelineEntry };
	MessageEdited: { id: MessageId };
	/** No `emoji` takes the agent's reaction back. */
	MessageReacted: { id: MessageId; agent: AgentId; emoji: string | null };
	MessageDeletedForEveryone: { id: MessageId };
	MessageDeletedForMe: { id: MessageId };
	/** The messages from `author`, up to `up_to`, reached a hub. */
	MessagesReachedHub: { author: DeviceId; up_to: MessageId };
	/** The messages from `author`, up to `up_to`, reached another member. */
	MessagesDelivered: { author: DeviceId; up_to: MessageId };
	/** I have read the messages from `author` up to `up_to`. */
	MessagesRead: { author: DeviceId; up_to: MessageId };
	GroupMembersChanged: object;
}

type Handlers = {
	[Type in keyof ChatEvents]: (payload: ChatEvents[Type]) => void;
};

function cacheUpdates(queryClient: QueryClient, chatId: ChatId): Handlers {
	return {
		MessageCreated: ({ entry }) => {
			placeEntry(queryClient, chatId, entry);
			// A message written before the chat's contact request was accepted
			// is created again, in the chat's own log, once it is.
			if (entry.kind === 'message') {
				void readAgain(queryClient, chatKeys.message(chatId, entry.id));
			}
		},
		MessageEdited: ({ id }) =>
			void readAgain(queryClient, chatKeys.message(chatId, id)),
		MessageReacted: ({ id, agent, emoji }) =>
			setReaction(queryClient, chatId, id, agent, emoji),
		MessageDeletedForEveryone: ({ id }) =>
			setDeletedForEveryone(queryClient, chatId, id),
		MessageDeletedForMe: ({ id }) => forgetMessage(queryClient, chatId, id),
		MessagesReachedHub: ({ author, up_to }) =>
			setDeliveryMarkers(queryClient, chatId, author, { hub: up_to }),
		MessagesDelivered: ({ author, up_to }) =>
			setDeliveryMarkers(queryClient, chatId, author, { delivered: up_to }),
		MessagesRead: ({ author, up_to }) =>
			setReadMarker(queryClient, chatId, { author, upTo: up_to }),
		// A change of members is a new entry of the group's timeline.
		GroupMembersChanged: () =>
			void readAgain(queryClient, chatKeys.timeline(chatId)),
	};
}

type ChatEvent = {
	[Type in keyof ChatEvents]: {
		type: Type;
		payload: ChatEvents[Type] & { chat_id: ChatId };
	};
}[keyof ChatEvents];

function handle<Type extends keyof ChatEvents>(
	handlers: Handlers,
	type: Type,
	payload: ChatEvents[Type],
): void {
	handlers[type](payload);
}

/** Keep the cache of the chat's messages current with what the backend says
 * changed, until the returned function is called. */
export function listenToChatEvents(
	queryClient: QueryClient,
	chatId: ChatId,
): () => void {
	// No event was heard for what changed while nothing listened.
	void readMessagesAgain(queryClient, chatId);

	const handlers = cacheUpdates(queryClient, chatId);
	let unlisten: (() => void) | undefined;
	let stopped = false;
	listen<ChatEvent>('dashchat://system-event', ({ payload: event }) => {
		if (event.type in handlers && event.payload.chat_id === chatId) {
			handle(handlers, event.type, event.payload);
		}
	}).then(stopListening => {
		if (stopped) stopListening();
		else unlisten = stopListening;
	});
	return () => {
		stopped = true;
		if (unlisten !== undefined) unlisten();
	};
}
