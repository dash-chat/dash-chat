import { DeviceId } from '../p2panda/types';
import { ChatId, ChatRef } from '../types';

const DIRECT_CHAT_PREFIX = 'direct:';

/** The id of our direct chat with the device `peer`. It is the same before
 * and after the contact request between us is accepted. */
export function directChatIdOf(peer: DeviceId): ChatId {
	return `${DIRECT_CHAT_PREFIX}${peer}`;
}

/** The id of the chat that `chat` names. */
export function chatIdOf(chat: ChatRef): ChatId {
	return chat.type === 'Direct' ? directChatIdOf(chat.payload) : chat.payload;
}

/** How an operation in our device group names the chat `chatId`. */
export function chatRefOf(chatId: ChatId): ChatRef {
	return chatId.startsWith(DIRECT_CHAT_PREFIX)
		? { type: 'Direct', payload: chatId.slice(DIRECT_CHAT_PREFIX.length) }
		: { type: 'Group', payload: chatId };
}
