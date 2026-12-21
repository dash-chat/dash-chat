import type { AgentId, DeviceId, EntryId, MessageId, VersionId } from './ids';
import type { MediaBundle } from './media';

/** An entry as a timeline lists it: its id and where it sorts. */
export interface ChatEntryReference {
	id: EntryId;
	timestamp: number;
}

export interface ChatEntryHeader {
	id: EntryId;
	timestamp: number;
	author: AgentId;
}

export interface ReplyTo {
	message: MessageId;
	version: VersionId;
}

/** What a message was sent with. What it says now is its `MessageState`. */
export interface Message extends ChatEntryHeader {
	id: MessageId;
	kind: 'message';
	replyTo: ReplyTo | null;
	media: MediaBundle | null;
}

/** The entries of a timeline between `from` and `to`. No `from` means the
 * timeline has nothing older, no `to` that the page is open towards whatever
 * comes next. */
export interface TimelinePage {
	from: ChatEntryReference | null;
	to: ChatEntryReference | null;
	entries: ChatEntryReference[];
}

export interface ChatSummary {
	last: ChatEntryReference | null;
	unread: number;
}

export interface LiveMessageState {
	status: 'sent' | 'edited';
	version: VersionId;
	reactions: Record<AgentId, string>;
}

export interface DeletedMessageState {
	status: 'deletedForEveryone';
}

export interface UndecryptableMessageState {
	status: 'undecryptable';
}

export type MessageState =
	| LiveMessageState
	| DeletedMessageState
	| UndecryptableMessageState;

export interface Version {
	id: VersionId;
	text: string;
}

/** How far into an author's messages I have read. There is none for an
 * author I have read nothing from. */
export interface ReadMarker {
	author: DeviceId;
	upTo: MessageId;
}

/** The last of an author's messages to have reached each stage. */
export interface DeliveryMarkers {
	author: DeviceId;
	hub: MessageId | null;
	delivered: MessageId | null;
}
