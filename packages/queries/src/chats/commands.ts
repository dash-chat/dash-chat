import {
	type ChatId,
	type DeviceId,
	type OutgoingMedia,
	opReferenceKey,
} from 'dash-chat-types';

import { invokeAfterSetup } from '../invoke-after-setup';
import { readPerTick } from '../per-tick';
import type {
	DeliveryMarkers,
	Message,
	MessageEntry,
	MessageId,
	ReadMarker,
	SortKey,
	TimelineEntry,
	TimelinePage,
	Version,
	VersionId,
} from './types';

/** The newest `limit` entries of the timeline before `to`, or every entry in
 * `[from, to)` when `from` is given. */
export function getTimelinePage(
	chatId: ChatId,
	from: SortKey | null,
	to: SortKey | null,
	limit: number,
): Promise<TimelinePage> {
	return invokeAfterSetup('get_timeline_page', { chatId, from, to, limit });
}

/** `null` for a message the chat does not have. */
export const getMessage = readPerTick<MessageId, Message>(
	(chatId, messageIds) =>
		invokeAfterSetup('get_messages', { chatId, messageIds }),
	opReferenceKey,
	message => message.id,
);

export const getVersion = readPerTick<VersionId, Version>(
	(chatId, versionIds) =>
		invokeAfterSetup('get_versions', { chatId, versionIds }),
	opReferenceKey,
	version => version.id,
);

export const getDeliveryMarkers = readPerTick<DeviceId, DeliveryMarkers>(
	(chatId, authors) =>
		invokeAfterSetup('get_delivery_markers', { chatId, authors }),
	author => author,
	delivery => delivery.author,
);

/** The messages of the chat whose text holds `query`, whatever its case,
 * oldest first. */
export function searchMessages(
	chatId: ChatId,
	query: string,
): Promise<MessageId[]> {
	return invokeAfterSetup('search_messages', { chatId, query });
}

/** Resolves to the timeline entry of the message. */
export function sendMessage(
	chatId: ChatId,
	message: string,
	media: OutgoingMedia | null,
	replyTo: MessageId | null,
): Promise<MessageEntry> {
	return invokeAfterSetup('send_message_in_reply', {
		chatId,
		message,
		media,
		replyTo,
	});
}

export function editMessage(
	chatId: ChatId,
	messageId: MessageId,
	text: string,
): Promise<void> {
	return invokeAfterSetup('edit_message_text', { chatId, messageId, text });
}

/** No `emoji` takes our reaction back. */
export function reactToMessage(
	chatId: ChatId,
	messageId: MessageId,
	emoji: string | null,
): Promise<void> {
	return invokeAfterSetup('react_to_message', { chatId, messageId, emoji });
}

export function deleteMessageForEveryone(
	chatId: ChatId,
	messageId: MessageId,
): Promise<void> {
	return invokeAfterSetup('delete_message_for_everyone', {
		chatId,
		messageId,
	});
}

export function deleteMessageForMe(
	chatId: ChatId,
	messageId: MessageId,
): Promise<void> {
	return invokeAfterSetup('delete_message_only_for_me', { chatId, messageId });
}

/** The message of the chat sent nearest in time to `at`, in milliseconds
 * since the UNIX epoch. `null` for a chat without messages. */
export function messageNearestTo(
	chatId: ChatId,
	at: number,
): Promise<MessageId | null> {
	return invokeAfterSetup('get_message_nearest_to', { chatId, at });
}

export function getReadMarkers(chatId: ChatId): Promise<ReadMarker[]> {
	return invokeAfterSetup('get_read_markers', { chatId });
}

/** Mark `messages` as read, and with them every message before the newest
 * of them in the timeline. Resolves to the markers that advanced. */
export function markMessagesAsRead(
	chatId: ChatId,
	messages: MessageId[],
): Promise<ReadMarker[]> {
	return invokeAfterSetup('mark_messages_as_read', { chatId, messages });
}
