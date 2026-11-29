import {
	type ChatId,
	type ChatPayload,
	type DeviceGroupPayload,
	type DeviceId,
	type Hash,
	type Profile,
	personalTopicFor,
} from 'dash-chat-stores';

import type { FakeBackend, Person } from './backend.ts';

export function minutesAgo(minutes: number): number {
	return Date.now() - minutes * 60_000;
}

/** Write a chat operation to `backend` as `author`'s device, resolving to its
 * hash. */
export function chatOperation(
	backend: FakeBackend,
	author: DeviceId,
	chatId: ChatId,
	payload: ChatPayload,
	timestamp: number,
): Hash {
	return backend.write(author, chatId, { type: 'Chat', payload }, timestamp);
}

/** Write a message of nothing but text to `backend` as `author`'s device,
 * resolving to its hash. */
export function textMessage(
	backend: FakeBackend,
	author: DeviceId,
	chatId: ChatId,
	message: string,
	timestamp: number,
): Hash {
	return chatOperation(
		backend,
		author,
		chatId,
		{ type: 'Message', payload: { message, media: null } },
		timestamp,
	);
}

/** Write an operation of the backend's own person to their device group: who
 * they added, blocked… */
export function deviceGroupOperation(
	backend: FakeBackend,
	payload: DeviceGroupPayload,
	timestamp: number,
): Hash {
	return backend.write(
		backend.me.deviceId,
		backend.me.deviceGroupTopic,
		{ type: 'DeviceGroupPayload', payload },
		timestamp,
	);
}

/** Announce `profile` to `backend` as `person`'s. */
export function profileOperation(
	backend: FakeBackend,
	person: Person,
	profile: Profile,
	timestamp?: number,
): Hash {
	return backend.write(
		person.deviceId,
		personalTopicFor(person.agentId),
		{
			type: 'Announcements',
			payload: { type: 'SetProfile', payload: profile },
		},
		timestamp,
	);
}
