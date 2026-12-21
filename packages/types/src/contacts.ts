import type { AgentId, ChatId, DeviceId } from './ids';
import type { Profile } from './profiles';

export interface Contact {
	agentId: AgentId;
	chatId: ChatId;
	addedAt: number;
	blocked: boolean;
}

/** The requester is not in the profiles yet, so the request carries their
 * profile. */
export interface IncomingContactRequest {
	agentId: AgentId;
	deviceId: DeviceId;
	chatId: ChatId;
	receivedAt: number;
	profile: Profile;
}

/** Goes by device: whose agent it is stays unknown until they accept. */
export interface OutgoingContactRequest {
	deviceId: DeviceId;
	chatId: ChatId;
	sentAt: number;
	profileName: string;
}
