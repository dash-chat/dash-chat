import type { ChatId, Hash } from 'dash-chat-stores';

import { invokeAfterSetup } from '../invoke-after-setup';

/** A message or a control event of a group chat, by the hash of its
 * operation. */
export interface TimelineEntry {
	kind: 'message' | 'control';
	hash: Hash;
	/** Milliseconds since the UNIX epoch. */
	timestamp: number;
}

/** Entries that follow one another in a chat, oldest first. */
export interface TimelinePage {
	entries: TimelineEntry[];
	hasOlder: boolean;
}

/** The newest `limit` entries of the group chat's timeline written before
 * `before`, in milliseconds since the UNIX epoch, or its newest ones without
 * it. */
export function getTimelinePage(
	chatId: ChatId,
	before: number | null,
	limit: number,
): Promise<TimelinePage> {
	return invokeAfterSetup('get_timeline_page', { chatId, before, limit });
}
