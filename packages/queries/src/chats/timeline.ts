import type { DeviceId, Hash } from 'dash-chat-stores';

/** Something a chat shows, with what places it among the rest. */
export interface TimelineEvent<E> {
	hash: Hash;
	event: E;
	/** Milliseconds since the UNIX epoch. */
	timestamp: number;
	/** Who sent it, for a message. */
	sender: DeviceId | undefined;
}

/** The events of a day, in runs that are shown as one block: a sender's
 * messages within a minute of each other, or consecutive events that are
 * not messages. */
export interface TimelineDay<E> {
	day: Date;
	eventsGroups: Array<Array<[Hash, E]>>;
}

const SAME_BLOCK_INTERVAL_MS = 60 * 1000;

function startOfDay(timestamp: number): Date {
	const day = new Date(timestamp);
	day.setHours(0, 0, 0, 0);
	return day;
}

function continuesBlock<E>(
	previous: TimelineEvent<E>,
	next: TimelineEvent<E>,
): boolean {
	if (previous.sender === undefined || next.sender === undefined) {
		return previous.sender === next.sender;
	}
	return (
		previous.sender === next.sender &&
		next.timestamp - previous.timestamp < SAME_BLOCK_INTERVAL_MS
	);
}

/** The `events` written from `from` on, in the order they were written,
 * grouped for display. */
export function timelineDays<E>(
	events: Array<TimelineEvent<E>>,
	from: number,
): Array<TimelineDay<E>> {
	const loaded = events
		.filter(event => event.timestamp >= from)
		.sort((a, b) => a.timestamp - b.timestamp || a.hash.localeCompare(b.hash));
	const days: Array<TimelineDay<E>> = [];
	let previous: TimelineEvent<E> | undefined;
	for (const event of loaded) {
		const day = startOfDay(event.timestamp);
		const currentDay = days.at(-1);
		const row: [Hash, E] = [event.hash, event.event];
		if (currentDay === undefined || day > currentDay.day) {
			days.push({ day, eventsGroups: [[row]] });
		} else if (previous !== undefined && continuesBlock(previous, event)) {
			currentDay.eventsGroups.at(-1)!.push(row);
		} else {
			currentDay.eventsGroups.push([row]);
		}
		previous = event;
	}
	return days;
}
