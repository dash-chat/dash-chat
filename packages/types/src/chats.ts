import type { AgentId, EntryId, MessageId, VersionId } from './ids';
import type { MediaBundle } from './media';

/** An entry as a timeline lists it: its id and where it sorts. */
export interface TimelineEntryReference {
	id: EntryId;
	// Orders the timeline without reading the entry.
	timestamp: number;
}

export interface EntryBase {
	id: EntryId;
	timestamp: number;
	author: AgentId;
}

export interface ReplyTo {
	message: MessageId;
	version: VersionId;
}

/** What a message was sent with. What it says now is its `MessageState`. */
export interface MessageCreated extends EntryBase {
	id: MessageId;
	kind: 'messageCreated';
	replyTo: ReplyTo | null;
	media: MediaBundle | null;
}

/** The entries of a timeline between `from` and `to`, oldest first. No `from`
 * means the timeline has nothing older, no `to` that the page is open towards
 * whatever comes next. */
export interface TimelinePage {
	from: TimelineEntryReference | null;
	to: TimelineEntryReference | null;
	entries: TimelineEntryReference[];
}

export interface ChatSummary {
	last: EntryId | null;
	unread: number;
}

export interface LiveMessageState {
	status: 'sent' | 'edited';
	version: VersionId;
	text: string;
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

/** How far into an author's messages I have read. */
export interface ReadMarker {
	author: AgentId;
	upTo: MessageId;
}
