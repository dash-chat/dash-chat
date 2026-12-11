import { type UnsubscribeFunction } from 'emittery';

import { LogsClient, waitForOperation } from '../p2panda/logs-client';
import { AgentId, DeviceId, type TopicId } from '../p2panda/types';
import { ChatId, Payload } from '../types';
import { invokeAfterSetup } from '../utils/invoke-after-setup';
import { onSystemEvent } from '../utils/system-events';

export interface Profile {
	name: string;
	surname: string | undefined;
	avatar: string | undefined;
	about: string | undefined;
}

export function fullName(profile: Profile): string {
	return `${profile.name}${profile.surname ? ` ${profile.surname}` : ''}`;
}

export interface IContactsClient {
	/// Profiles

	myAgentId(): Promise<AgentId>;

	myDeviceId(): Promise<DeviceId>;

	// Resolve the agent id recorded for a device pubkey, if the contact is
	// established. Undefined while an outgoing request is still pending.
	agentForDevice(devicePubkey: DeviceId): Promise<AgentId | undefined>;

	/** Devices were introduced as belonging to agents. */
	onAgentsIntroduced(
		handler: (agents: Record<DeviceId, AgentId>) => void,
	): UnsubscribeFunction;

	/** A newer profile arrived; `agentId` is undefined while the publishing
	 * device's agent is unknown. */
	onProfileChanged(
		handler: (agentId: AgentId | undefined) => void,
	): UnsubscribeFunction;

	// Sets the profile for this user
	setProfile(profile: Profile): Promise<void>;

	// Returns the cached profile for the given agent, if one has been stored
	// locally (for example from a ContactRequestAccept).
	getProfile(agentId: AgentId): Promise<Profile | undefined>;

	/// contacts

	// Creates a new contact code string to be shared
	createContactCode(): Promise<string>;

	activeInboxTopics(): Promise<TopicId[]>;

	// getContacts(): Promise<Array<VerifyingKey>>;

	/** Adds the contact the encoded contact code belongs to, returning their
	 * device, which is what our direct chat with them goes by. */
	addContact(code: string): Promise<DeviceId>;

	/** The device our direct chat `chatId` is with, once its contact request
	 * was accepted. */
	directChatPeer(chatId: ChatId): Promise<DeviceId | undefined>;

	/** The id our direct chat with `peerDeviceId` is read and written under
	 * until the contact request between us is accepted. */
	pendingDirectChatId(peerDeviceId: DeviceId): Promise<ChatId>;

	// Accept an incoming contact request
	/** Accepts the contact request of `agentId`, returning the id their
	 * direct chat goes by from then on. */
	acceptContact(agentId: AgentId): Promise<ChatId>;

	// Block a contact
	blockContact(agentId: AgentId): Promise<void>;

	// Unblock a contact
	unblockContact(agentId: AgentId): Promise<void>;

	// Report a contact to the mailboxes we're connected to
	reportContact(agentId: AgentId): Promise<void>;

	// Remove contact
	// removeContact(contact: ContactId): Promise<void>;

	/// Contact Requests

	// // Send contact request to the given user
	// sendContactRequest(userId: UserId): Promise<void>;

	// // Accept contact request for the given user
	// acceptContactRequest(userId: UserId): Promise<void>;

	// // Reject contact request for the given user
	// rejectContactRequest(userId: UserId): Promise<void>;

	// // Cancel contact request for the given user
	// cancelContactRequest(userId: UserId): Promise<void>;
}

export class ContactsClient implements IContactsClient {
	constructor(protected logsClient: LogsClient<Payload>) {}

	myAgentId(): Promise<AgentId> {
		return invokeAfterSetup('my_agent_id');
	}

	myDeviceId(): Promise<DeviceId> {
		return invokeAfterSetup('my_device_id');
	}

	async agentForDevice(devicePubkey: DeviceId): Promise<AgentId | undefined> {
		return (
			(await invokeAfterSetup<AgentId | null>('agent_for_device', {
				devicePubkey,
			})) ?? undefined
		);
	}

	onAgentsIntroduced(
		handler: (agents: Record<DeviceId, AgentId>) => void,
	): UnsubscribeFunction {
		return onSystemEvent('AgentsIntroduced', event =>
			handler(event.payload.agents),
		);
	}

	onProfileChanged(
		handler: (agentId: AgentId | undefined) => void,
	): UnsubscribeFunction {
		return onSystemEvent('ProfileChanged', event =>
			handler(event.payload.agent_id ?? undefined),
		);
	}

	async setProfile(profile: Profile): Promise<void> {
		return invokeAfterSetup('set_profile', {
			profile,
		});
	}

	async getProfile(agentId: AgentId): Promise<Profile | undefined> {
		return (
			(await invokeAfterSetup<Profile | null>('get_profile', {
				agentId,
			})) ?? undefined
		);
	}

	createContactCode(): Promise<string> {
		return invokeAfterSetup('create_contact_code');
	}

	activeInboxTopics(): Promise<TopicId[]> {
		return invokeAfterSetup('active_inbox_topics');
	}

	async addContact(contactCode: string): Promise<DeviceId> {
		return invokeAfterSetup('add_contact', { contactCode });
	}

	async directChatPeer(chatId: ChatId): Promise<DeviceId | undefined> {
		return (
			(await invokeAfterSetup<DeviceId | null>('direct_chat_peer', {
				chatId,
			})) ?? undefined
		);
	}

	pendingDirectChatId(peerDeviceId: DeviceId): Promise<ChatId> {
		return invokeAfterSetup('pending_direct_chat_id', { peerDeviceId });
	}

	async acceptContact(agentId: AgentId): Promise<ChatId> {
		return await invokeAfterSetup('accept_contact', { agentId });
	}

	async blockContact(agentId: AgentId): Promise<void> {
		await invokeAfterSetup('block_contact', { agentId });
	}

	async unblockContact(agentId: AgentId): Promise<void> {
		await invokeAfterSetup('unblock_contact', { agentId });
	}

	async reportContact(agentId: AgentId): Promise<void> {
		await invokeAfterSetup('report_contact', { agentId });
	}

	// getContacts(): Promise<Array<VerifyingKey>> {
	// 	return invokeAfterSetup('get_contacts');
	// }

	// removeContact(contactId: ContactId): Promise<void> {
	// 	return invokeAfterSetup('remove_contact', {
	// 		contactId,
	// 	});
	// }
}
