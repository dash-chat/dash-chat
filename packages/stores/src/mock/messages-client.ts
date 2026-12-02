import type { IMessagesClient } from '../chats/messages-client';
import type { Hash, TopicId } from '../p2panda/types';
import type { ChatId, OutgoingMedia } from '../types';
import { type LocalStorageLogsClient } from './client';
import { hashOfMockOpReference, mockOpReference } from './op-reference';

export class MockMessagesClient implements IMessagesClient {
	constructor(
		private logsClient: LocalStorageLogsClient,
		private deviceGroupTopicId: TopicId,
	) {}

	async sendMessage(
		chatId: ChatId,
		message: string,
		_media: OutgoingMedia | null,
		reply: Hash | null,
	): Promise<Hash> {
		return this.logsClient.create(chatId, {
			type: 'Chat',
			payload: {
				type: 'Message',
				payload: {
					message,
					media: null,
					reply: reply ? mockOpReference(reply) : undefined,
				},
			},
		});
	}

	async markMessagesRead(
		_chatId: ChatId,
		_messageHashes: Hash[],
	): Promise<void> {}

	async sendReaction(
		chatId: ChatId,
		target: Hash,
		emoji: string | null,
	): Promise<void> {
		await this.logsClient.create(chatId, {
			type: 'Chat',
			payload: {
				type: 'Reaction',
				payload: { emoji, target: mockOpReference(target) },
			},
		});
	}

	async editMessage(
		chatId: ChatId,
		editHash: Hash,
		message: string,
	): Promise<Hash> {
		return this.logsClient.create(chatId, {
			type: 'Chat',
			payload: {
				type: 'EditMessage',
				payload: { message, target: mockOpReference(editHash) },
			},
		});
	}

	// Walk the edit chain from the target back to the original message so a
	// delete covers the whole chain, mirroring the backend.
	private async editChainHashes(
		chatId: ChatId,
		targetHash: Hash,
	): Promise<Hash[]> {
		const author = await this.logsClient.myPubKey();
		const log = await this.logsClient.getLog(chatId, author);
		const hashes = [targetHash];
		let current = targetHash;
		for (let i = 0; i < log.length; i++) {
			const op = log.find(o => o.hash === current);
			const body = op?.body;
			if (body?.type !== 'Chat' || body.payload.type !== 'EditMessage') break;
			current = hashOfMockOpReference(body.payload.payload.target);
			hashes.push(current);
		}
		return hashes;
	}

	async deleteMessageForEveryone(
		chatId: ChatId,
		targetHash: Hash,
	): Promise<Hash> {
		const hashes = await this.editChainHashes(chatId, targetHash);
		return this.logsClient.create(chatId, {
			type: 'Chat',
			payload: {
				type: 'DeleteMessage',
				payload: { targets: hashes.map(mockOpReference) },
			},
		});
	}

	async deleteMessageForMe(chatId: ChatId, targetHash: Hash): Promise<Hash> {
		// The store passes the original message hash, but resolve the root
		// defensively (editChainHashes walks back to it) so the whole message is
		// referenced regardless of which version was pointed at.
		const chain = await this.editChainHashes(chatId, targetHash);
		const messageHash = chain[chain.length - 1];
		return this.logsClient.create(this.deviceGroupTopicId, {
			type: 'DeviceGroupPayload',
			payload: {
				type: 'DeleteForMe',
				payload: {
					chat_id: chatId,
					message: mockOpReference(messageHash),
				},
			},
		});
	}
}
