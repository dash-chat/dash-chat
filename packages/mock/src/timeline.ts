import type {
	DeliveryMarkers,
	Message,
	MessageId,
	ReadMarker,
	SortKey,
	TimelineEntry,
	TimelinePage,
	Version,
} from 'dash-chat-queries';
import {
	type AgentId,
	type DeviceId,
	type Hash,
	type OpReference,
	type Payload,
	type SimplifiedOperation,
	type Message as StoreMessage,
	type Tombstones,
	logsToMessages,
	opReferenceKey,
	opsInCausalOrder,
} from 'dash-chat-stores';

import { hashOfMockOpReference, mockOpReference } from './op-reference';

type Operation = SimplifiedOperation<Payload>;

export interface ChatSources {
	chatOps: Operation[];
	/** The operations of what the chat shows among its messages: a group's
	 * control operations, or in a direct chat the ones by which we reported,
	 * blocked or unblocked the peer. */
	otherOps: Operation[];
	tombstones: Tombstones;
	deviceAgents: Record<DeviceId, AgentId>;
}

/** A chat as the backend serves it. Messages and versions are by the
 * `opReferenceKey` of their id. */
export interface Chat {
	entries: TimelineEntry[];
	messages: Map<string, Message>;
	versions: Map<string, Version>;
	/** The operation that created each message. */
	messageOps: Map<string, Operation>;
}

/** What the backend tells of a chat's messages as they change. */
export type MessageEvent =
	| {
			type: 'MessageCreated';
			payload: { chat_id: string; entry: TimelineEntry };
	  }
	| { type: 'MessageEdited'; payload: { chat_id: string; id: MessageId } }
	| {
			type: 'MessageReacted';
			payload: {
				chat_id: string;
				id: MessageId;
				agent: AgentId;
				emoji: string | null;
			};
	  }
	| {
			type: 'MessageDeletedForEveryone' | 'MessageDeletedForMe';
			payload: { chat_id: string; id: MessageId };
	  }
	| {
			type: 'MessagesReachedHub' | 'MessagesDelivered';
			payload: { chat_id: string; author: DeviceId; up_to: MessageId };
	  };

function sortKey(
	lamport: number,
	timestamp: number,
	author: DeviceId,
	hash: Hash,
): SortKey {
	const padded = (n: number) => String(n).padStart(20, '0');
	return `${padded(lamport)}-${padded(timestamp)}-${author}-${hash}`;
}

/** The operation that created the message `reference` names a version of. */
function messageOpOf(
	byHash: Map<Hash, Operation>,
	reference: OpReference,
): Operation | undefined {
	const op = byHash.get(hashOfMockOpReference(reference));
	const body = op?.body;
	return body?.type === 'Chat' && body.payload.type === 'EditMessage'
		? messageOpOf(byHash, body.payload.payload.target)
		: op;
}

function replyToOf(
	op: Operation,
	byHash: Map<Hash, Operation>,
	tombstones: Tombstones,
): Message['replyTo'] {
	const body = op.body;
	const replied =
		body?.type === 'Chat' && body.payload.type === 'Message'
			? body.payload.payload.reply
			: undefined;
	const messageOp = replied && messageOpOf(byHash, replied);
	if (!replied || !messageOp) return null;
	return {
		message: mockOpReference(messageOp.hash),
		version: replied,
		deletedForMe: tombstones[messageOp.hash] === 'DeletedForMe',
	};
}

function originalText(op: Operation): string {
	const body = op.body;
	return body?.type === 'Chat' && body.payload.type === 'Message'
		? body.payload.payload.message
		: '';
}

function served(
	old: StoreMessage,
	op: Operation,
	byHash: Map<Hash, Operation>,
	tombstones: Tombstones,
): { message: Message; versions: Version[] } | undefined {
	if (old.reference === undefined || old.content === 'undecryptable') {
		return undefined;
	}
	const header = {
		id: old.reference,
		author: old.author,
		sentAt: old.timestamp,
		replyTo: replyToOf(op, byHash, tombstones),
	};
	if (old.content === 'deleted-for-everyone') {
		return {
			message: { ...header, replyTo: null, status: 'deletedForEveryone' },
			versions: [],
		};
	}
	const versions: Version[] = [
		{ id: old.reference, text: originalText(op) },
		...old.content.editHistory.map(edit => ({
			id: mockOpReference(edit.hash),
			text: edit.text,
		})),
	];
	return {
		message: {
			...header,
			status: versions.length > 1 ? 'edited' : 'sent',
			version: versions.at(-1)!.id,
			text: old.content.message,
			media: old.content.media,
			reactions: old.content.reactions,
		},
		versions,
	};
}

interface Orderable {
	entry: { kind: 'message'; id: MessageId } | { kind: 'other'; id: Hash };
	hash: Hash;
	timestamp: number;
	lamport: number;
	author: DeviceId;
}

/** `orderables` as entries of the timeline, in its order. One without a
 * lamport takes the highest among those timestamped at or before it. */
function entriesOf(orderables: Orderable[]): TimelineEntry[] {
	let highestLamport = 0;
	return orderables
		.sort(
			(a, b) => a.timestamp - b.timestamp || a.author.localeCompare(b.author),
		)
		.map(({ entry, hash, timestamp, lamport, author }) => {
			highestLamport = Math.max(highestLamport, lamport);
			const key = sortKey(lamport || highestLamport, timestamp, author, hash);
			return { ...entry, key };
		})
		.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}

export function chatOf(sources: ChatSources): Chat {
	const chatOps = [...sources.chatOps].sort(
		(a, b) =>
			a.header.timestamp - b.header.timestamp || a.hash.localeCompare(b.hash),
	);
	const byHash = new Map(chatOps.map(op => [op.hash, op]));
	const reduced = logsToMessages(
		opsInCausalOrder(chatOps),
		sources.tombstones,
		sources.deviceAgents,
		{},
	);

	const chat: Chat = {
		entries: [],
		messages: new Map(),
		versions: new Map(),
		messageOps: new Map(),
	};
	const orderables: Orderable[] = sources.otherOps.map(op => ({
		entry: { kind: 'other', id: op.hash },
		hash: op.hash,
		timestamp: op.header.timestamp,
		lamport: 0,
		author: op.header.verifying_key,
	}));
	for (const [hash, old] of Object.entries(reduced)) {
		const op = byHash.get(hash);
		const read = op && served(old, op, byHash, sources.tombstones);
		if (!op || !read) continue;
		const key = opReferenceKey(read.message.id);
		chat.messages.set(key, read.message);
		chat.messageOps.set(key, op);
		for (const version of read.versions) {
			chat.versions.set(opReferenceKey(version.id), version);
		}
		orderables.push({
			entry: { kind: 'message', id: read.message.id },
			hash,
			timestamp: old.timestamp,
			lamport: old.lamport,
			author: old.author,
		});
	}
	chat.entries = entriesOf(orderables);
	return chat;
}

/** The newest `limit` entries before `to`, or every entry in `[from, to)`
 * when `from` is given. */
export function timelinePage(
	entries: TimelineEntry[],
	from: SortKey | null,
	to: SortKey | null,
	limit: number,
): TimelinePage {
	const beforeTo = entries.filter(entry => to === null || entry.key < to);
	const page =
		from === null
			? beforeTo.slice(-limit)
			: beforeTo.filter(entry => entry.key >= from);
	const hasOlder = entries.length > 0 && page[0] !== entries[0];
	return {
		from: hasOlder ? (from ?? page[0]?.key ?? null) : null,
		to,
		entries: page,
	};
}

/** The messages whose text holds `query`, whatever its case, oldest first. */
export function searchMessages(chat: Chat, query: string): MessageId[] {
	const lowercaseQuery = query.toLowerCase();
	return chat.entries.flatMap(entry => {
		if (entry.kind !== 'message') return [];
		const message = chat.messages.get(opReferenceKey(entry.id));
		const holdsQuery =
			message !== undefined &&
			message.status !== 'deletedForEveryone' &&
			message.text.toLowerCase().includes(lowercaseQuery);
		return holdsQuery ? [entry.id] : [];
	});
}

/** How far `author`'s messages have got, when the hubs hold all there is or
 * nothing, and another member acknowledged their log up to `ackedSeq`. */
export function deliveryMarkersOf(
	chat: Chat,
	author: DeviceId,
	onHub: boolean,
	ackedSeq: number | undefined,
): DeliveryMarkers {
	const theirs = chat.entries.flatMap(entry =>
		entry.kind === 'message' &&
		chat.messages.get(opReferenceKey(entry.id))?.author === author
			? [entry.id]
			: [],
	);
	const acked = theirs.filter(id => {
		const op = chat.messageOps.get(opReferenceKey(id));
		return (
			ackedSeq !== undefined &&
			op !== undefined &&
			op.header.seq_num <= ackedSeq
		);
	});
	return {
		author,
		hub: onHub ? (theirs.at(-1) ?? null) : null,
		delivered: acked.at(-1) ?? null,
	};
}

/** The message sent nearest in time to `at`: of two as near, the older. */
export function messageNearestTo(chat: Chat, at: number): MessageId | null {
	const distance = (message: Message) => Math.abs(message.sentAt - at);
	const nearest = [...chat.messages.values()]
		.sort((a, b) => a.sentAt - b.sentAt)
		.reduce<
			Message | undefined
		>((nearest, message) => (nearest === undefined || distance(message) < distance(nearest) ? message : nearest), undefined);
	return nearest?.id ?? null;
}

/** The messages among `entries` that `me` did not write, in their order. */
function ofOthers(
	chat: Chat,
	entries: TimelineEntry[],
	me: DeviceId,
): Message[] {
	return entries.flatMap(entry => {
		const message =
			entry.kind === 'message'
				? chat.messages.get(opReferenceKey(entry.id))
				: undefined;
		return message !== undefined && message.author !== me ? [message] : [];
	});
}

/** How far into each other author's messages `me` has read: `read` holds the
 * `opReferenceKey` of each message that was marked as read. */
export function readMarkersOf(
	chat: Chat,
	read: Set<string>,
	me: DeviceId,
): ReadMarker[] {
	const newestRead = new Map<DeviceId, MessageId>();
	for (const message of ofOthers(chat, chat.entries, me)) {
		if (read.has(opReferenceKey(message.id))) {
			newestRead.set(message.author, message.id);
		}
	}
	return [...newestRead].map(([author, upTo]) => ({ author, upTo }));
}

/** The unread messages that reading `messages` reads: reading a message is
 * having read every message before it in the timeline. */
export function readAlongWith(
	chat: Chat,
	read: Set<string>,
	me: DeviceId,
	messages: MessageId[],
): Message[] {
	const keys = new Set(messages.map(opReferenceKey));
	const newest = chat.entries
		.map(
			entry => entry.kind === 'message' && keys.has(opReferenceKey(entry.id)),
		)
		.lastIndexOf(true);
	return ofOthers(chat, chat.entries.slice(0, newest + 1), me).filter(
		message => !read.has(opReferenceKey(message.id)),
	);
}
