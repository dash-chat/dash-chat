import type {
	AgentId,
	DeviceId,
	Hash,
	MediaBundle,
	OpReference,
} from 'dash-chat-types';

export type MessageId = OpReference;
/** The first version of a message goes by the message's own id. */
export type VersionId = OpReference;

/** Where an entry sits in a chat's timeline. Compares, as the string it is,
 * as the entries are displayed. */
export type SortKey = string;

/** An entry of a chat's timeline: a message, or anything else that is shown
 * among the messages (a group-control event, our blocking of the peer),
 * which goes by the hash of its operation. */
export type TimelineEntry = { key: SortKey } & (
	| { kind: 'message'; id: MessageId }
	| { kind: 'other'; id: Hash }
);

export type MessageEntry = Extract<TimelineEntry, { kind: 'message' }>;

/** The entries of a timeline whose keys are in `[from, to)`. No `from` means
 * the timeline has nothing older, no `to` that the page is open towards
 * whatever comes next. */
export interface TimelinePage {
	from: SortKey | null;
	to: SortKey | null;
	entries: TimelineEntry[];
}

/** The last of an author's messages in a chat to have reached each stage. */
export interface DeliveryMarkers {
	author: DeviceId;
	hub: MessageId | null;
	delivered: MessageId | null;
}

/** How far into an author's messages in a chat I have read. There is none for
 * an author I have read nothing from. */
export interface ReadMarker {
	author: DeviceId;
	/** The newest of the author's messages that I have read. */
	upTo: MessageId;
}

export type DeliveryStatus = 'sending' | 'hub' | 'delivered';

/** The text a message had from one edit to the next. */
export interface Version {
	id: VersionId;
	text: string;
}

export interface ReplyTo {
	message: MessageId;
	/** The version of `message` that was replied to. */
	version: VersionId;
	deletedForMe: boolean;
}

export interface MessageHeader {
	id: MessageId;
	author: DeviceId;
	sentAt: number;
	replyTo: ReplyTo | null;
}

export interface MessageContent {
	/** The current version, whose text `text` is. */
	version: VersionId;
	text: string;
	media: MediaBundle | null;
	reactions: Record<AgentId, string>;
}

export type LiveMessage = MessageHeader &
	MessageContent & { status: 'sent' | 'edited' };
export type DeletedMessage = MessageHeader & { status: 'deletedForEveryone' };
export type Message = LiveMessage | DeletedMessage;

export function isLive(message: Message): message is LiveMessage {
	return message.status !== 'deletedForEveryone';
}
