import type { Row } from 'dash-chat-queries';
import type { DeviceId } from 'dash-chat-stores';

/** The rows of a day, in runs that are shown as one block: a sender's
 * messages within a minute of each other, or consecutive other events. */
export interface Day<R> {
	day: Date;
	blocks: R[][];
}

const SAME_BLOCK_INTERVAL_MS = 60 * 1000;

function startOfDay(at: number): Date {
	const day = new Date(at);
	day.setHours(0, 0, 0, 0);
	return day;
}

/** What places a row among its neighbours. No `sender` for a row that is not
 * a message. */
interface Placement {
	sender: DeviceId | undefined;
	at: number;
}

function placement<Other>(row: Row<Other>): Placement {
	return row.kind === 'message'
		? { sender: row.message.author, at: row.message.sentAt }
		: { sender: undefined, at: row.at };
}

function continuesBlock(previous: Placement, next: Placement): boolean {
	if (previous.sender === undefined || next.sender === undefined) {
		return previous.sender === next.sender;
	}
	return (
		previous.sender === next.sender &&
		Math.abs(next.at - previous.at) < SAME_BLOCK_INTERVAL_MS
	);
}

/** `rows`, which are in display order, grouped for display. */
export function inDays<Other>(rows: Array<Row<Other>>): Array<Day<Row<Other>>> {
	const days: Array<Day<Row<Other>>> = [];
	let previous: Placement | undefined;
	for (const row of rows) {
		const placed = placement(row);
		const day = startOfDay(placed.at);
		const currentDay = days.at(-1);
		// Not a new day for a row the order places after one stamped a day
		// later: the day headers must not go back.
		if (currentDay === undefined || day > currentDay.day) {
			days.push({ day, blocks: [[row]] });
		} else if (previous !== undefined && continuesBlock(previous, placed)) {
			currentDay.blocks.at(-1)!.push(row);
		} else {
			currentDay.blocks.push([row]);
		}
		previous = placed;
	}
	return days;
}
