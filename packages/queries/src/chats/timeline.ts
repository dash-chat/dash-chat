import {
	type ChatId,
	type DeviceId,
	type Hash,
	opReferenceKey,
} from 'dash-chat-types';

import { messageQuery } from './queries';
import type {
	DeliveryMarkers,
	DeliveryStatus,
	Message,
	ReadMarker,
	TimelineEntry,
} from './types';

/** An event of the timeline that is not a message, as the page holds it. */
export interface OtherEvent<Other> {
	event: Other;
	at: number;
}

/** A row of the timeline. A message's `key` is the `opReferenceKey` of its
 * id. `delivery` is told of my own messages, `unread` of everyone else's. */
export type Row<Other> =
	| {
			kind: 'message';
			key: string;
			message: Message;
			delivery?: DeliveryStatus;
			unread?: boolean;
	  }
	| ({ kind: 'other'; key: Hash } & OtherEvent<Other>);

/** The rows of a timeline that are held so far, and whether a message is
 * still being read for one of the others. */
export interface LoadedRows<Other> {
	rows: Array<Row<Other>>;
	pending: boolean;
}

/** What the rows of a timeline are told from, besides its messages. */
export interface RowSources<Other> {
	otherEvents: Record<Hash, OtherEvent<Other>>;
	me: DeviceId;
	/** Of `me`. `undefined` while they load. */
	deliveryMarkers: DeliveryMarkers | undefined;
	/** `undefined` while they load. */
	readMarkers: ReadMarker[] | undefined;
}

/** The queries of the messages `entries` name, combined into the rows of the
 * timeline, in its order. An entry whose message or event is not held has no
 * row. For `createQueries`. */
export const timelineRows = <Other>(
	chatId: ChatId,
	entries: TimelineEntry[],
	{ otherEvents, me, deliveryMarkers, readMarkers }: RowSources<Other>,
) => ({
	queries: entries.flatMap(entry =>
		entry.kind === 'message' ? [messageQuery(chatId, entry.id)] : [],
	),
	combine: (
		results: Array<{ data: Message | null | undefined; isPending: boolean }>,
	): LoadedRows<Other> => {
		const messages = new Map(
			results.flatMap(({ data }) =>
				data ? [[opReferenceKey(data.id), data] as const] : [],
			),
		);
		const rows = entries.flatMap((entry): Array<Row<Other>> => {
			if (entry.kind === 'message') {
				const key = opReferenceKey(entry.id);
				const message = messages.get(key);
				return message ? [{ kind: 'message', key, message }] : [];
			}
			const other = otherEvents[entry.id];
			return other ? [{ kind: 'other', key: entry.id, ...other }] : [];
		});
		return {
			rows: withUnread(
				withDelivery(rows, me, deliveryMarkers),
				me,
				readMarkers,
			),
			pending: results.some(result => result.isPending),
		};
	},
});

/** `rows`, which are in the timeline's order, each of `author`'s messages
 * saying how far it has got. A message `markers` name that is not among
 * the rows is older than all of them. */
function withDelivery<Other>(
	rows: Array<Row<Other>>,
	author: DeviceId,
	markers: DeliveryMarkers | undefined,
): Array<Row<Other>> {
	if (markers === undefined) return rows;
	const theirs = rows.flatMap(row =>
		row.kind === 'message' && row.message.author === author ? [row.key] : [],
	);
	const place = new Map(theirs.map((key, i) => [key, i]));
	const lastReached = (upTo: DeliveryMarkers['hub']) =>
		upTo === null ? -1 : (place.get(opReferenceKey(upTo)) ?? -1);
	const lastDelivered = lastReached(markers.delivered);
	const lastOnHub = lastReached(markers.hub);
	return rows.map(row => {
		const i = place.get(row.key);
		if (row.kind !== 'message' || i === undefined) return row;
		const reached: DeliveryStatus =
			i <= lastDelivered ? 'delivered' : i <= lastOnHub ? 'hub' : 'sending';
		return { ...row, delivery: reached };
	});
}

/** `rows`, which are in the timeline's order, each message that `me` did not
 * write saying whether I have yet to read it: it comes after its author's
 * marker, or its author has none. A marker's message that is not among the
 * rows is older than all of them. */
function withUnread<Other>(
	rows: Array<Row<Other>>,
	me: DeviceId,
	markers: ReadMarker[] | undefined,
): Array<Row<Other>> {
	if (markers === undefined) return rows;
	const shown = new Set(rows.map(row => row.key));
	const markerOf = new Map(
		markers.map(({ author, upTo }) => [author, opReferenceKey(upTo)]),
	);
	const pastTheirMarker = new Set<DeviceId>();
	return rows.map(row => {
		if (row.kind !== 'message' || row.message.author === me) return row;
		const { author } = row.message;
		const marker = markerOf.get(author);
		const unread =
			marker === undefined || !shown.has(marker) || pastTheirMarker.has(author);
		if (row.key === marker) pastTheirMarker.add(author);
		return { ...row, unread };
	});
}
