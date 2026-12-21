import type { ChatEntryHeader, Message } from './chats';

export interface ContactBlocked extends ChatEntryHeader {
	kind: 'contactBlocked';
}

export interface ContactUnblocked extends ChatEntryHeader {
	kind: 'contactUnblocked';
}

export interface ContactReported extends ChatEntryHeader {
	kind: 'contactReported';
	mailboxCount: number;
}

export type ModerationEntry =
	| ContactBlocked
	| ContactUnblocked
	| ContactReported;

export type DirectChatEntry = Message | ModerationEntry;
