import { reactive } from 'signalium';

import { type IMessagesClient } from '../chats/messages-client';
import { Message, MessagesStore } from '../chats/messages-store';
import { fullName } from '../contacts/contacts-client';
import {
	CONTACT_CODE_EXPIRY_MS,
	ContactReport,
	ContactsStore,
} from '../contacts/contacts-store';
import { MessageAckStore } from '../message-acks/message-ack-store';
import { LogsStore } from '../p2panda/logs-store';
import { AgentId, DeviceId, Hash } from '../p2panda/types';
import { TombstoneStore } from '../tombstones/tombstone-store';
import { BlockEvent, ChatId, ChatSummary, Payload } from '../types';
import {
	EventWithProvenance,
	groupEventsInDays,
} from '../utils/group-events-in-days';

export type DirectChatEvent =
	| { kind: 'message'; message: Message }
	| { kind: 'report'; report: ContactReport }
	| { kind: 'block'; event: BlockEvent };

// Store tied to the direct chat with a specific device
export class DirectChatStore {
	messages: MessagesStore;

	constructor(
		protected logsStore: LogsStore<Payload>,
		protected contactsStore: ContactsStore,
		protected tombstoneStore: TombstoneStore,
		messageAckStore: MessageAckStore,
		public peerDeviceId: DeviceId,
		messagesClient: IMessagesClient,
	) {
		this.messages = new MessagesStore(
			logsStore,
			contactsStore,
			tombstoneStore,
			messageAckStore,
			() => this.chatId(),
			messagesClient,
			reactive(async () => await this.isBlocked()),
			reactive(async () => []),
		);
	}

	/** The established contact on the other side, if any. */
	private contact = reactive(async () => {
		const agentId = await this.contactsStore.agentForDevice(this.peerDeviceId);
		if (agentId === undefined) return undefined;
		return (await this.contactsStore.contacts())[agentId];
	});

	/** The id the chat's operations are read and written under: the space
	 * created for it once its contact request was accepted, and until then a
	 * placeholder that both sides derive. */
	chatId = reactive(async (): Promise<ChatId> => {
		const contact = await this.contact();
		if (contact !== undefined) return contact.chatId;
		return await this.contactsStore.pendingDirectChatId(this.peerDeviceId);
	});

	/** The outgoing contact request this chat originated from, if any. */
	private outgoingRequest = reactive(async () => {
		const requests = await this.contactsStore.outgoingContactRequests();
		return requests.find(request => request.devicePubkey === this.peerDeviceId);
	});

	peerAgentId = reactive(async (): Promise<AgentId | undefined> => {
		const contact = await this.contact();
		if (contact !== undefined) return contact.agentId;
		const request = await this.contactRequest();
		return request?.agentId;
	});

	isBlocked = reactive(async (): Promise<boolean> => {
		const agentId = await this.peerAgentId();
		if (agentId === undefined) return false;
		return await this.contactsStore.isBlocked(agentId);
	});

	peerProfile = reactive(async () => {
		const agentId = await this.peerAgentId();
		if (agentId === undefined) return undefined;
		const request = await this.contactRequest();
		if (request) return request.profile;
		return await this.contactsStore.profiles(agentId);
	});

	peerName = reactive(async (): Promise<string> => {
		const profile = await this.peerProfile();
		if (profile) return fullName(profile);
		const request = await this.outgoingRequest();
		return request?.profileName ?? '';
	});

	contactRequest = reactive(async () => {
		const contactRequests = await this.contactsStore.contactRequests();
		return contactRequests.find(
			request => request.devicePubkey === this.peerDeviceId,
		);
	});

	// TODO: pre-accept: until the peer accepts, this chat has no space to
	// publish into (the acceptor creates it), so the page hides the composer
	// while our request is unanswered. Remove once pre-accept messages can be
	// sent (queued or otherwise).
	pendingOutgoingRequest = reactive(async () => {
		if ((await this.contact()) !== undefined) return undefined;
		const request = await this.outgoingRequest();
		if (request === undefined) return undefined;
		if (Date.now() - request.timestamp >= CONTACT_CODE_EXPIRY_MS) {
			return undefined;
		}
		return request;
	});

	groupedEvents = reactive(async () => {
		const messages = await this.messages.messages();
		const agentId = await this.peerAgentId();
		const reports =
			agentId === undefined ? {} : await this.contactsStore.reports(agentId);
		const blockHistory =
			agentId === undefined
				? {}
				: await this.contactsStore.blockHistory(agentId);
		const peerName = await this.peerName();

		const eventsWithProvenance: Record<
			Hash,
			EventWithProvenance<DirectChatEvent>
		> = {};
		const devices = new Set<DeviceId>();

		for (const [hash, message] of Object.entries(messages)) {
			devices.add(message.author);
			eventsWithProvenance[hash] = {
				event: { kind: 'message', message },
				author: message.author,
				timestamp: message.timestamp,
				lamport: message.lamport,
				type: 'Message',
			};
		}

		for (const [hash, report] of Object.entries(reports)) {
			devices.add(report.author);
			eventsWithProvenance[hash] = {
				event: { kind: 'report', report },
				author: report.author,
				timestamp: report.timestamp,
				lamport: 0,
				type: 'ReportContact',
			};
		}

		for (const [hash, block] of Object.entries(blockHistory)) {
			devices.add(block.author);
			eventsWithProvenance[hash] = {
				event: {
					kind: 'block',
					event: {
						kind: block.blocked ? 'contact_blocked' : 'contact_unblocked',
						contactName: peerName === '' ? undefined : peerName,
						timestamp: block.timestamp,
					},
				},
				author: block.author,
				timestamp: block.timestamp,
				lamport: 0,
				type: 'Block',
			};
		}

		const agentsSets = Array.from(devices).map(a => [a]);

		return groupEventsInDays(eventsWithProvenance, agentsSets);
	});

	summary = reactive(async (): Promise<ChatSummary> => {
		const profile = await this.peerProfile();
		const contact = await this.contact();
		const request = await this.contactRequest();
		const outgoing = await this.outgoingRequest();
		const message = await this.messages.lastMessage();
		const blocked = await this.isBlocked();

		const incomingRequest = contact === undefined ? request : undefined;
		const outgoingRequest = contact === undefined ? outgoing : undefined;
		const lastEvent: ChatSummary['lastEvent'] =
			incomingRequest !== undefined
				? {
						kind: 'contact_request',
						timestamp: message?.timestamp ?? incomingRequest.timestamp,
					}
				: message
					? {
							kind: 'message',
							content: message.content,
							timestamp: message.timestamp,
						}
					: outgoingRequest !== undefined
						? {
								kind: 'contact_request_sent',
								timestamp: outgoingRequest.timestamp,
							}
						: {
								kind: 'contact_added',
								timestamp: contact?.addedTimestamp ?? 0,
							};

		return {
			type: 'DirectChat',
			peerDeviceId: this.peerDeviceId,
			chatId: await this.chatId(),
			blocked,
			name: await this.peerName(),
			avatar: profile?.avatar,
			lastEvent,
			unreadMessages: Math.max(
				await this.messages.unreadCount(),
				request !== undefined && !blocked ? 1 : 0,
			),
			waitingForProfile: profile === undefined ? true : undefined,
		};
	});
}
