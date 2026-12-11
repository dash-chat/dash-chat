import { Bodyless, Message } from './chats/messages-store';
import { Profile } from './contacts/contacts-client';
import { OpReference } from './p2panda/simplified-types';
import {
	AgentId,
	DeviceId,
	Hash,
	TopicId,
	VerifyingKey,
} from './p2panda/types';

export type ChatId = TopicId;

export interface SpaceControlMessage {
	hash: Hash;
	author: AgentId;
	timestamp: number;
	// spaces_args: SpacesArgs,
}

export interface ChatReaction {
	/// The emoji to react with.
	/// Use None to "remove" the prior reaction.
	emoji: string | null;
	/// The message being reacted to.
	target: OpReference;
}

/**
 * A renderable photo attachment. Carries only the blob `hash` and metadata —
 * never the raw bytes. The bytes live in the iroh-blobs store and are loaded
 * lazily via the `irohblob://` URI scheme (see `mediaSrc` / `loadMediaBytes`).
 */
export interface PhotoAttachment {
	/** Blob hash of the stored bytes. */
	hash: Hash;
	/** Encoded size in bytes, from the stored metadata. */
	size: number;
	name: string;
	mime_type: string;
	/** Pixel dimensions measured by the sender, for sizing the placeholder
	 * before the blob loads. */
	width: number;
	height: number;
}

/** A renderable non-image file attachment. See `Photo` — hash + metadata only. */
export interface FileAttachment {
	hash: Hash;
	size: number;
	name: string;
	mime_type: string;
}

export interface VoiceNote {
	hash: Hash;
	mime_type: string;
	duration_ms: number;
	waveform: Uint8Array;
}

/**
 * Renderable media attached to a chat message. A message has either a set of
 * photos, a single file, or a single voice note. Built from a log's
 * `MediaBundle` via `mediaBundleToAttachment`; carries hashes, not bytes.
 */
export type MediaAttachment =
	| { kind: 'photos'; photos: PhotoAttachment[] }
	| { kind: 'file'; file: FileAttachment }
	| { kind: 'voice_note'; voice_note: VoiceNote };

/**
 * Raw bytes leaving the composer for the backend to store. `data` carries raw
 * bytes — NOT base64; in-process it is a `Uint8Array`, and over Tauri JSON IPC
 * a `Vec<u8>` arrives as `number[]`. This is the *only* media shape that holds
 * bytes: once `store_media` has stored them, all reads go through `irohblob://`.
 * Mirrors `dashchat_node::OutgoingMedia`.
 */
export type OutgoingMedia =
	| { kind: 'photos'; photos: OutgoingPhoto[] }
	| { kind: 'file'; file: OutgoingFile }
	| { kind: 'voice_note'; voice_note: OutgoingVoiceNote };

export interface OutgoingPhoto {
	data: Uint8Array;
	name: string;
	mime_type: string;
	width: number;
	height: number;
}

export interface OutgoingFile {
	data: Uint8Array;
	name: string;
	mime_type: string;
}

export interface OutgoingVoiceNote {
	data: Uint8Array;
	mime_type: string;
	duration_ms: number;
	waveform: Uint8Array;
}

/**
 * Metadata for a single stored blob. A message log carries these in place of
 * the raw bytes; the bytes live in the iroh-blobs store and are fetched lazily
 * via the `irohblob://` URI scheme. Mirrors the `#[serde(tag = "kind")]` enum
 * `dashchat_node::MediaMetadata`: each variant carries only what its kind needs.
 */
export type MediaMetadata =
	| {
			kind: 'Photo';
			name: string;
			mime_type: string;
			size: number;
			width: number;
			height: number;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  }
	| {
			kind: 'File';
			name: string;
			mime_type: string;
			size: number;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  }
	| {
			kind: 'VoiceNote';
			mime_type: string;
			size: number;
			duration_ms: number;
			waveform: Uint8Array;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  };

/** Matches `dashchat_node::MediaBundle`, which serializes as a flat array. */
export type MediaBundle = MediaMetadata[];

/**
 * Convert the blob metadata stored in a message log into the renderable
 * `MediaAttachment` shape. Mirrors `Node::load_media`: a lone file becomes a `file`
 * attachment, otherwise the items become `photos`. The resulting photos/file
 * carry only a `hash` (no bytes).
 */
export function mediaBundleToAttachment(
	meta: MediaBundle | null | undefined,
): MediaAttachment | null {
	if (!meta || meta.length === 0) return null;
	const file = meta.find(item => item.kind === 'File');
	if (file) {
		return {
			kind: 'file',
			file: {
				name: file.name,
				mime_type: file.mime_type,
				size: file.size,
				hash: file.hash,
			},
		};
	}
	const voiceNote = meta.find(item => item.kind === 'VoiceNote');
	if (voiceNote) {
		return {
			kind: 'voice_note',
			voice_note: {
				mime_type: voiceNote.mime_type,
				duration_ms: voiceNote.duration_ms,
				waveform: voiceNote.waveform,
				hash: voiceNote.hash,
			},
		};
	}
	const photos: PhotoAttachment[] = meta
		.filter(item => item.kind === 'Photo')
		.map(item => ({
			name: item.name,
			mime_type: item.mime_type,
			size: item.size,
			width: item.width,
			height: item.height,
			hash: item.hash,
		}));
	return photos.length > 0 ? { kind: 'photos', photos } : null;
}

/**
 * V1 (Versioned) form of `ChatMessageContent` — matches the serialization in
 * `crates/dashchat-node/src/chat/message.rs`. Sent messages are always V1.
 */
export type MessageContentV1 = {
	message: string;
	/** Stored/wire form: a flat `MediaBundle` (bytes live in the blob store,
	 * fetched lazily via `irohblob://`). Consumers derive the photos/file/voice
	 * grouping from this list at render time. */
	media: MediaBundle | null;
	/** The operation this message replies to (a `Message` or
	 * `EditMessage` in the same chat, any author's log). Absent on the wire
	 * for non-replies. */
	reply?: OpReference;
	/** Lamport counter assigned by the sender's node; the primary display
	 * ordering criterion (timestamp and author tie-break). Absent on messages
	 * from clients that predate the field. */
	lamport?: number;
};
export type MessageContent = MessageContentV1;

export interface GroupInfo {
	name: string;
	description: string | undefined;
	image: string | undefined;
}

export interface EditMessagePayload {
	/** The corrected text. Media cannot be edited. */
	message: string;
	/** The message (or prior edit) being edited; edits chain linearly. */
	target: OpReference;
}

export interface DeleteMessagePayload {
	/** The complete edit chain being deleted: the original message plus every
	 * edit (a single reference when the message was never edited). */
	targets: OpReference[];
}

export type ChatPayload =
	| { type: 'Message'; payload: MessageContent }
	| { type: 'Reaction'; payload: ChatReaction }
	| { type: 'EditMessage'; payload: EditMessagePayload }
	| { type: 'DeleteMessage'; payload: DeleteMessagePayload }
	| {
			type: 'JoinGroup';
			payload: { chat_id: string; add_member_operation_hash: Hash };
	  }
	| { type: 'GroupInfo'; payload: GroupInfo }
	| { type: 'SetProfile'; payload: Profile }
	| { type: 'MessageAck'; payload: MessageAckPayload }
	| { type: 'IntroduceAgents'; payload: { agents: Record<DeviceId, AgentId> } };

/** An entry in a `MessageAck` map: the latest operation of one author that the
 * acker has processed. Covers everything at or below `seq` in that author's
 * log. */
export interface AckedOp {
	reference: OpReference;
	seq: number;
}

/** Delta-encoded delivery acknowledgement, mirroring the backend
 * `ChatPayload::MessageAck`: only entries that changed since the acker's
 * previous ack are present. */
export interface MessageAckPayload {
	acks: Record<DeviceId, AckedOp>;
}

/** Per author of a chat topic, the highest operation acked by any device of a
 * different agent. Drives the "delivered" message status. */
export type MessageAcks = Record<DeviceId, AckedOp>;

/** The delivery progression of an outgoing message: not yet sent anywhere,
 * arrived at a mailbox, or received by a device of another group member. */
export type MessageDeliveryStatus = 'sending' | 'mailbox' | 'delivered';

/** How an operation in our device group names a chat: a direct chat by the
 * device it is with, which it keeps when its contact request is accepted. */
export type ChatRef =
	| { type: 'Direct'; payload: DeviceId }
	| { type: 'Group'; payload: ChatId };

export interface ReadMessagesPayload {
	chat: ChatRef;
	messages: OpReference[];
}

export interface DeleteForMePayload {
	chat: ChatRef;
	/** The original message being deleted. Its edit chain (present and future)
	 * is tombstoned transitively by the backend, so only the root is named
	 * here — unlike `DeleteMessagePayload`, which lists the whole chain. */
	message: OpReference;
}

/** Why an operation was tombstoned, mirroring the backend `TombstoneReason`. A
 * delete-for-everyone still shows a "deleted" placeholder for the author's
 * message; a delete-for-me vanishes with no trace. */
export type TombstoneReason = 'DeletedForEveryone' | 'DeletedForMe';

export type SystemEvent =
	| { type: 'GroupChatAdded'; payload: { chat_id: ChatId } }
	| { type: 'GroupMembersChanged'; payload: { chat_id: ChatId } }
	| { type: 'DirectChatAccepted'; payload: { peer: DeviceId; chat_id: ChatId } }
	| { type: 'AgentsIntroduced'; payload: { agents: Record<DeviceId, AgentId> } }
	| {
			type: 'ProfileChanged';
			/** `agent_id` is null while the device's agent is unknown. */
			payload: { device_id: DeviceId; agent_id: AgentId | null };
	  }
	| {
			type: 'Tombstones';
			payload: {
				topic: TopicId;
				hashes: Hash[];
				reason: TombstoneReason;
			};
	  }
	| {
			type: 'MessageAcks';
			payload: {
				topic: TopicId;
				/** Only the entries that changed, pre-filtered to ackers of a
				 * different agent than the author; fold with max seq per author. */
				acks: Record<DeviceId, AckedOp>;
			};
	  };

export interface Tombstone {
	hash: Hash;
	reason: TombstoneReason;
}

export type Tombstones = Record<Hash, TombstoneReason>;

export type DeviceGroupPayload =
	| { type: 'SetProfile'; payload: Profile }
	| {
			type: 'AddContact';
			payload: {
				agent_id: AgentId;
				direct_chat_topic_id: ChatId;
				device_pubkey: DeviceId;
			};
	  }
	| {
			type: 'PendingContactRequest';
			payload: {
				device_pubkey: DeviceId;
				profile_name: string;
				direct_chat_topic_id: ChatId;
			};
	  }
	| { type: 'RejectContactRequest'; payload: AgentId }
	| { type: 'BlockAgent'; payload: AgentId }
	| { type: 'UnblockAgent'; payload: AgentId }
	| { type: 'ReadMessages'; payload: ReadMessagesPayload }
	| { type: 'DeleteForMe'; payload: DeleteForMePayload }
	| { type: 'ReportContact'; payload: ReportContactPayload };

/** Written after at least one mailbox accepted a report of `agent_id`. */
export interface ReportContactPayload {
	agent_id: AgentId;
	device_ids: DeviceId[];
	mailbox_ids: string[];
}

export type InboxPayload = {
	type: 'ContactRequest';
	payload: {
		profile: Profile;
		agent_id: AgentId;
		reply_topic: TopicId;
		expires_at: number;
	};
};

/** `p2panda_auth::processor::GroupsArgs`; `action` is not modeled here. */
export interface GroupControlPayload {
	group_id: VerifyingKey;
	dependencies: Hash[];
}

export type Payload =
	| { type: 'Chat'; payload: ChatPayload }
	| { type: 'DeviceGroupPayload'; payload: DeviceGroupPayload }
	| { type: 'Inbox'; payload: InboxPayload }
	| { type: 'GroupControl'; payload: GroupControlPayload };

export type MessageId = string;

export type GroupControlEvent =
	| {
			kind: 'group_created';
			isMine: boolean;
			iAmInitialMember: boolean;
			creatorName: string | undefined;
			timestamp: number;
	  }
	| {
			kind: 'group_member_added';
			isMine: boolean;
			addedByMe: boolean;
			memberName: string | undefined;
			adminName: string | undefined;
			timestamp: number;
	  }
	| {
			kind: 'group_member_removed';
			isMine: boolean;
			removedByMe: boolean;
			memberName: string | undefined;
			adminName: string | undefined;
			timestamp: number;
	  }
	| {
			kind: 'group_member_left';
			isMine: boolean;
			memberName: string | undefined;
			timestamp: number;
	  }
	| {
			kind: 'group_member_promoted';
			isMine: boolean;
			promotedByMe: boolean;
			memberName: string | undefined;
			adminName: string | undefined;
			timestamp: number;
	  }
	| {
			kind: 'group_member_demoted';
			demotedByMe: boolean;
			memberName: string | undefined;
			adminName: string | undefined;
			timestamp: number;
	  };

export type BlockEvent = {
	kind: 'contact_blocked' | 'contact_unblocked';
	contactName: string | undefined;
	timestamp: number;
};

/** A single version of a message's text, with the time it was authored. */
export interface MessageVersion {
	hash: string;
	text: string;
	timestamp: number;
}

/** The live, renderable body of a message: its text, media, reactions and edit
 * history. */
export interface MessageBody {
	message: string;
	media: MediaBundle | null;
	reactions: Record<AgentId, string>;
	editHistory: MessageVersion[];
}

/** The renderable content of a message, or `'deleted-for-everyone'` once a
 * delete op replaces the body entirely — dropping text, media, reactions and
 * edits — and it renders as the deleted placeholder. An operation that does
 * not decrypt renders as the `'undecryptable'` placeholder. */
export type MessageDisplay =
	| MessageBody
	| 'deleted-for-everyone'
	| 'undecryptable';

/** Whether a message still has a live body. Written as a type guard so the
 * `true` branch narrows `content` to `MessageBody`. */
export function hasBody(content: MessageDisplay): content is MessageBody {
	return typeof content !== 'string';
}

export function isMessage(message: Message | Bodyless): message is Message {
	return 'content' in message;
}

/** Whether a message was deleted for everyone. */
export function isDeleted(
	content: MessageDisplay,
): content is 'deleted-for-everyone' {
	return content === 'deleted-for-everyone';
}

/** Whether a message stands in for an operation that does not decrypt. */
export function isUndecryptable(
	content: MessageDisplay,
): content is 'undecryptable' {
	return content === 'undecryptable';
}

export type ChatSummaryLastEvent =
	| {
			kind: 'message';
			content: MessageDisplay;
			authorName?: string;
			timestamp: number;
	  }
	| { kind: 'contact_request'; timestamp: number }
	| { kind: 'contact_request_sent'; timestamp: number }
	| { kind: 'contact_added'; timestamp: number }
	| GroupControlEvent;

export interface ChatSummary {
	type: 'GroupChat' | 'DirectChat';
	chatId: TopicId;
	/** Whether the direct-chat peer is blocked. Absent for group chats. */
	blocked?: boolean;
	unreadMessages: number;
	name: string;
	avatar: string | undefined;
	lastEvent: ChatSummaryLastEvent;
	waitingForProfile?: true;
}
