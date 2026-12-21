import type { ChatEntryHeader, Message } from './chats';

export interface ContactRequestReceived extends ChatEntryHeader {
	kind: 'contactRequestReceived';
}

export interface ContactRequestSent extends ChatEntryHeader {
	kind: 'contactRequestSent';
}

export interface ContactAdded extends ChatEntryHeader {
	kind: 'contactAdded';
}

export type ContactRequestEntry =
	| ContactRequestReceived
	| ContactRequestSent
	| ContactAdded;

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

export type DirectChatEntry = Message | ContactRequestEntry | ModerationEntry;
