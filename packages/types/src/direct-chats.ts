import type { EntryBase, MessageCreated } from './chats';

export interface ContactBlocked extends EntryBase {
	kind: 'contactBlocked';
}

export interface ContactUnblocked extends EntryBase {
	kind: 'contactUnblocked';
}

export interface ContactReported extends EntryBase {
	kind: 'contactReported';
	mailboxCount: number;
}

export type ModerationEntry =
	| ContactBlocked
	| ContactUnblocked
	| ContactReported;

export type DirectChatEntry = MessageCreated | ModerationEntry;
