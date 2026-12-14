import { SimplifiedOperation } from '../p2panda/simplified-types';
import { Hash } from '../p2panda/types';
import { ChatId, OutgoingMedia, Payload } from '../types';
import { invokeAfterSetup } from '../utils/invoke-after-setup';

export interface IMessagesClient {
	sendMessage(
		chatId: ChatId,
		message: string,
		media: OutgoingMedia | null,
		reply: Hash | null,
	): Promise<Hash>;
	markMessagesRead(chatId: ChatId, messageHashes: Hash[]): Promise<void>;
	sendReaction(
		chatId: ChatId,
		target: Hash,
		emoji: string | null,
	): Promise<void>;
	editMessage(chatId: ChatId, editHash: Hash, message: string): Promise<Hash>;
	deleteMessageForEveryone(chatId: ChatId, targetHash: Hash): Promise<Hash>;
	deleteMessageForMe(chatId: ChatId, targetHash: Hash): Promise<Hash>;
	/** What was written into a direct chat before its contact request was
	 * accepted, by either side, as operations of the chat. Their log id and
	 * seq numbers are those of the preaccept log they sit in. */
	getPreacceptOps(chatId: ChatId): Promise<SimplifiedOperation<Payload>[]>;
}

export class MessagesClient implements IMessagesClient {
	async sendMessage(
		chatId: ChatId,
		message: string,
		media: OutgoingMedia | null,
		reply: Hash | null,
	): Promise<Hash> {
		return invokeAfterSetup('send_message', {
			chatId,
			message,
			media,
			reply,
		});
	}

	markMessagesRead(chatId: ChatId, messageHashes: Hash[]): Promise<void> {
		return invokeAfterSetup('mark_messages_read', {
			chatId,
			messageHashes,
		});
	}

	async sendReaction(
		chatId: ChatId,
		target: Hash,
		emoji: string | null,
	): Promise<void> {
		return invokeAfterSetup('send_reaction', {
			chatId,
			target,
			emoji,
		});
	}

	editMessage(chatId: ChatId, editHash: Hash, message: string): Promise<Hash> {
		return invokeAfterSetup('edit_message', {
			chatId,
			editHash,
			message,
		});
	}

	deleteMessageForEveryone(chatId: ChatId, targetHash: Hash): Promise<Hash> {
		return invokeAfterSetup('delete_message', {
			chatId,
			targetHash,
		});
	}

	deleteMessageForMe(chatId: ChatId, targetHash: Hash): Promise<Hash> {
		return invokeAfterSetup('delete_message_for_me', {
			chatId,
			targetHash,
		});
	}

	getPreacceptOps(chatId: ChatId): Promise<SimplifiedOperation<Payload>[]> {
		return invokeAfterSetup('get_preaccept_ops', { chatId });
	}
}
