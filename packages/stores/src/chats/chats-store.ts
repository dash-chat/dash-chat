import { reactive, signal } from 'signalium';

import { ContactsStore } from '../contacts/contacts-store';
import { DirectChatStore } from '../direct-chats/direct-chat-store';
import {
	GroupChatClient,
	type IGroupChatClient,
} from '../group-chats/group-chat-client';
import { GroupChatStore } from '../group-chats/group-chat-store';
import { MessageAckStore } from '../message-acks/message-ack-store';
import { LogsStore } from '../p2panda/logs-store';
import { DeviceId, VerifyingKey } from '../p2panda/types';
import { TombstoneStore } from '../tombstones/tombstone-store';
import { ChatId, ChatSummary, Payload } from '../types';
import { memo } from '../utils/memo';
import { type IChatsClient } from './chats-client';
import { type IMessagesClient, MessagesClient } from './messages-client';

export class ChatsStore {
	private groupChatVersion = signal(0);

	constructor(
		protected logsStore: LogsStore<Payload>,
		protected contactsStore: ContactsStore,
		protected tombstoneStore: TombstoneStore,
		protected messageAckStore: MessageAckStore,
		public client: IChatsClient,
	) {
		this.client.onGroupChatAdded(() => this.groupChatVersion.value++);
	}

	protected groupChatClient(): IGroupChatClient {
		return new GroupChatClient();
	}

	protected messagesClient(): IMessagesClient {
		return new MessagesClient();
	}

	private groupChatIds = reactive(async () => {
		void this.groupChatVersion.value;
		try {
			return await this.client.getGroupChats();
		} catch (err) {
			console.error('Failed to fetch group chats', err);
			throw err;
		}
	});

	async createGroup(initialMembers: VerifyingKey[]): Promise<GroupChatStore> {
		const chatId = await this.client.createGroup(initialMembers);
		this.groupChatVersion.value++;
		return this.groupChats(chatId);
	}

	async leaveGroup(chatId: ChatId): Promise<void> {
		await this.groupChats(chatId).client.leaveGroup(chatId);
	}

	groupChats = memo(
		(chatId: ChatId) =>
			new GroupChatStore(
				this.logsStore,
				this.contactsStore,
				this.tombstoneStore,
				this.messageAckStore,
				this.groupChatClient(),
				chatId,
				this.messagesClient(),
			),
	);

	directChats = memo(
		(peerDeviceId: DeviceId) =>
			new DirectChatStore(
				this.logsStore,
				this.contactsStore,
				this.tombstoneStore,
				this.messageAckStore,
				peerDeviceId,
				this.messagesClient(),
			),
	);

	allChatsSummaries = reactive(async () => {
		const [direct, groups] = await Promise.all([
			this.allDirectChatSummaries(),
			this.allGroupChatSummaries(),
		]);
		const summaries = [...direct, ...groups];
		summaries.sort((a, b) => b.lastEvent.timestamp - a.lastEvent.timestamp);
		return summaries;
	});

	unreadMessagesCount = reactive(async () => {
		const summaries = await this.allChatsSummaries();
		return summaries.reduce(
			(count, summary) => count + summary.unreadMessages,
			0,
		);
	});

	/** The peer of every direct chat, whatever its lifecycle state: established
	 * contacts, incoming contact requests, and outgoing requests awaiting
	 * their ack. */
	private allDirectChatPeers = reactive(async (): Promise<DeviceId[]> => {
		const [contacts, requests, outgoing] = await Promise.all([
			this.contactsStore.contacts(),
			this.contactsStore.contactRequests(),
			this.contactsStore.outgoingContactRequests(),
		]);
		const contactDevices = await Promise.all(
			Object.values(contacts).map(contact =>
				this.contactsStore.directChatPeer(contact.chatId),
			),
		);
		const peers = new Set<DeviceId>();
		for (const device of contactDevices) {
			if (device !== undefined) peers.add(device);
		}
		for (const request of requests) peers.add(request.devicePubkey);
		for (const request of outgoing) peers.add(request.devicePubkey);
		return Array.from(peers);
	});

	private allDirectChatSummaries = reactive(async () => {
		const peers = await this.allDirectChatPeers();
		return Promise.all(peers.map(peer => this.directChats(peer).summary()));
	});

	private allGroupChatSummaries = reactive(async () => {
		const groupChatIds = await this.groupChatIds();
		const summaries = await Promise.all(
			groupChatIds.map(chatId => this.groupChats(chatId).summary()),
		);
		return summaries.filter((s): s is ChatSummary => s !== undefined);
	});
}
