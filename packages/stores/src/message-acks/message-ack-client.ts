import { invokeAfterSetup } from 'dash-chat-types';
import { UnsubscribeFunction } from 'emittery';

import { chatIdOf } from '../chats/chat-ref';
import { ChatId, MessageAcks } from '../types';
import { onSystemEvent } from '../utils/system-events';

export interface IMessageAckClient {
	getMessageAcks(chatId: ChatId): Promise<MessageAcks>;
	onNewMessageAcks(
		chatId: ChatId,
		handler: (acks: MessageAcks) => void,
	): UnsubscribeFunction;
}

export class MessageAckClient implements IMessageAckClient {
	getMessageAcks(chatId: ChatId): Promise<MessageAcks> {
		return invokeAfterSetup('get_message_acks', { chatId });
	}

	onNewMessageAcks(
		chatId: ChatId,
		handler: (acks: MessageAcks) => void,
	): UnsubscribeFunction {
		return onSystemEvent('MessageAcks', event => {
			if (chatIdOf(event.payload.chat) === chatId) handler(event.payload.acks);
		});
	}
}
