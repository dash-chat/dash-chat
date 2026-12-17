import type { Day } from '$lib/messages/days';
import type { Row } from 'dash-chat-queries';
import type { DeviceId } from 'dash-chat-stores';

export interface UnreadDividerInfo {
	/** The row the divider is drawn over. */
	key: string | null;
	count: number;
}

/** Tracks the "N unread messages" divider of a chat page.
 *
 * The divider position is captured at the first unread peer message and then
 * stays sticky, so it doesn't shift as messages get marked read. Messages
 * sent before the page was entered (the backlog) always get the divider;
 * messages arriving while the user sits at the bottom don't — those are
 * auto-read on sight. The message list can hydrate over several renders after
 * mount, so `compute` keeps trying to capture until a divider is found; the
 * entry timestamp is what distinguishes backlog from live arrivals. */
export function createUnreadDividerTracker() {
	const enteredAt = Date.now();
	let capturedUnreadKey: string | null = null;

	function compute<Other>(
		days: ReadonlyArray<Day<Row<Other>>> | undefined,
		deviceId: DeviceId | undefined,
		isAtBottom: boolean,
	): UnreadDividerInfo {
		if (!days || !deviceId) {
			return { key: null, count: 0 };
		}

		const peerMessages = days
			.flatMap(day => day.blocks)
			.flat()
			.flatMap(row =>
				row.kind === 'message' && row.message.author !== deviceId ? [row] : [],
			);

		if (capturedUnreadKey === null) {
			// The first unread decides: anything after it is even newer.
			const first = peerMessages.find(row => row.unread === true);
			if (first && (first.message.sentAt <= enteredAt || !isAtBottom)) {
				capturedUnreadKey = first.key;
			}
		}

		if (capturedUnreadKey === null) return { key: null, count: 0 };

		// Count all peer messages from the divider position onwards. This is
		// stable when messages are marked as read (count doesn't drop) and
		// increases when new messages arrive.
		const start = peerMessages.findIndex(row => row.key === capturedUnreadKey);
		const count = start === -1 ? 0 : peerMessages.length - start;

		return { key: capturedUnreadKey, count };
	}

	/** Forget the captured divider (e.g. after the user sends a message). */
	function reset() {
		capturedUnreadKey = null;
	}

	return { compute, reset };
}
