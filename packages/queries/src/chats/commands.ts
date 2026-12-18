import type { ChatId, Hash } from 'dash-chat-stores';

import { invokeAfterSetup } from '../invoke-after-setup';

/** Messages that follow one another in a chat, oldest first. */
export interface MessagePage {
	messages: Array<{
		hash: Hash;
		/** Milliseconds since the UNIX epoch. */
		timestamp: number;
	}>;
	hasOlder: boolean;
}

/** The newest `limit` messages of the group chat written before `before`, in
 * milliseconds since the UNIX epoch, or its newest ones without it. */
export function getMessagePage(
	chatId: ChatId,
	before: number | null,
	limit: number,
): Promise<MessagePage> {
	return invokeAfterSetup('get_message_page', { chatId, before, limit });
}
