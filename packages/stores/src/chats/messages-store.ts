import { ReactivePromise, reactive } from 'signalium';

import { fullName } from '../contacts/contacts-client';
import { ContactsStore } from '../contacts/contacts-store';
import { MessageAckStore } from '../message-acks/message-ack-store';
import { LogsStore } from '../p2panda/logs-store';
import {
	OpReference,
	SimplifiedHeader,
	SimplifiedOperation,
	opReferenceKey,
} from '../p2panda/simplified-types';
import { AgentId, DeviceId, Hash, LogId } from '../p2panda/types';
import { TombstoneStore } from '../tombstones/tombstone-store';
import {
	ChatId,
	MessageDeliveryStatus,
	MessageDisplay,
	MessageVersion,
	OutgoingMedia,
	Payload,
	Tombstones,
	hasBody,
	isMessage,
	mediaBundleToAttachment,
} from '../types';
import { orderEventsAscending } from '../utils/group-events-in-days';
import { chatIdOf } from './chat-ref';
import { type IMessagesClient } from './messages-client';
import { dropOpsAuthoredWhileNotAMember } from './op-visibility';
import { type MessageReply } from './replies';

/** The window during which a message may be edited, measured from the original
 * message timestamp. Frontend operation timestamps are milliseconds since the
 * UNIX epoch (the backend serializes them as such), so this is 24h in ms. */
export const EDIT_WINDOW_MS = 24 * 60 * 60 * 1000;

/** The window during which a message may be deleted for everyone, measured
 * from the original message timestamp. Deleting a message for yourself is
 * always allowed. Mirrors `DELETE_WINDOW_MICROS` in
 * `crates/dashchat-node/src/chat/validation/delete.rs` (frontend timestamps
 * are ms). */
export const DELETE_FOR_EVERYONE_WINDOW_MS = 24 * 60 * 60 * 1000;

export interface Message {
	hash: string;
	/** The message payload with its reactions and edit history, or
	 * `'deleted-for-everyone'` once deleted. */
	content: MessageDisplay;
	timestamp: number;
	/** See `MessageContentV1.lamport`; `0` when the payload carries none or is
	 * gone (tombstoned). */
	lamport: number;
	author: DeviceId;
	logId: LogId;
	seqNum: number;
	replyQuote?: MessageReply;
	/** Set only on the viewer's own messages */
	deliveryStatus?: MessageDeliveryStatus;
}

export type Bodyless = {
	hash: string;
	timestamp: number;
	lamport: number;
	author: DeviceId;
	logId: LogId;
	seqNum: number;
};

/** What a direct chat holds from before its contact request was accepted. */
export interface PreacceptSource {
	/** The operations of both sides' preaccept logs. */
	ops: () => ReactivePromise<SimplifiedOperation<Payload>[]>;
	/** Whether the peer's contact request to us is still unanswered. */
	requestUnanswered: () => ReactivePromise<boolean>;
}

// The messages of a single chat, direct or group alike: the message log with
// reactions and read-tracking, plus the actions to publish into it.
export class MessagesStore {
	constructor(
		protected logsStore: LogsStore<Payload>,
		protected contactsStore: ContactsStore,
		protected tombstoneStore: TombstoneStore,
		protected messageAckStore: MessageAckStore,
		public chatId: ChatId,
		public client: IMessagesClient,
		public readOnly: () => ReactivePromise<boolean>,
		/** The chat's group-control ops, which decide when we were a member. */
		public controlOps: () => ReactivePromise<SimplifiedOperation<Payload>[]>,
		/** Set for a direct chat, whose first operations sit in preaccept logs. */
		public preaccept?: PreacceptSource,
	) {}

	private preacceptOps = reactive(async () =>
		this.preaccept === undefined ? [] : await this.preaccept.ops(),
	);

	/** Whether messages can be deleted: not those of a contact request we have
	 * not answered yet. */
	canDelete = reactive(
		async () =>
			this.preaccept === undefined ||
			!(await this.preaccept.requestUnanswered()),
	);

	/** The chat's own logs and, in a direct chat, what was written before its
	 * contact request was accepted. A preaccept operation republished into the
	 * chat keeps its reference, and counts once, as the chat's copy. */
	ops = reactive(async () => {
		const logs = await this.logsStore.logsForAllAuthors(this.chatId);
		return withPreacceptOps(
			Object.values(logs).flat(),
			await this.preacceptOps(),
		);
	});

	private devices = reactive(
		async () => new Set((await this.ops()).map(op => op.header.verifying_key)),
	);

	opsByTimestamp = reactive(async () =>
		[...(await this.ops())].sort(
			(a, b) =>
				a.header.timestamp - b.header.timestamp || a.hash.localeCompare(b.hash),
		),
	);

	opsAuthoredWhileAMember = reactive(async () =>
		dropOpsAuthoredWhileNotAMember(
			await this.opsByTimestamp(),
			await this.controlOps(),
			await this.contactsStore.myDeviceId(),
		),
	);

	/** The chat's visible ops, each after the ops it references. Reactions sit at
	 * the end, so this is an order to apply them in, not to display them in. */
	causalOps = reactive(async () => {
		const deviceAgents = await this.contactsStore.agentsForDevices(
			await this.devices(),
		);
		return opsInCausalOrder(
			await this.dropOpsAuthoredWhileBlocked(
				await this.opsAuthoredWhileAMember(),
				deviceAgents,
			),
		);
	});

	messages = reactive(async () => {
		const causalOps = await this.causalOps();
		const tombstones = await this.tombstoneStore.tombstones(this.chatId);
		const deviceAgents = await this.contactsStore.agentsForDevices(
			await this.devices(),
		);
		const deviceNames = await this.deviceNames();
		const myDeviceId = await this.contactsStore.myDeviceId();
		const messages = logsToMessages(
			causalOps,
			tombstones,
			deviceAgents,
			deviceNames,
		);
		const preacceptOps = await this.preacceptOps();
		const preacceptHashes = new Set(preacceptOps.map(op => op.hash));
		const originals = republishedOriginals(causalOps, preacceptOps);
		for (const message of Object.values(messages)) {
			if (message.author !== myDeviceId) continue;
			if (preacceptHashes.has(message.hash)) {
				message.deliveryStatus =
					await this.messageAckStore.preacceptDeliveryStatus(
						message.author,
						message.logId,
						message.seqNum,
					);
				continue;
			}
			const status = await this.messageAckStore.deliveryStatus(
				this.chatId,
				message.author,
				message.logId,
				message.seqNum,
			);
			const original = originals[message.hash];
			// A copy that has not caught up with its original must not go back
			// to sending.
			message.deliveryStatus =
				original === undefined
					? status
					: furthestDeliveryStatus(
							status,
							await this.messageAckStore.preacceptDeliveryStatus(
								original.header.verifying_key,
								original.header.log_id,
								original.header.seq_num,
							),
						);
		}
		return messages;
	});

	/** Drops chat ops authored while their author's agent was blocked. The
	 * backend rejects these at processing time, but sync still writes them to
	 * the raw op store, so a cold fetch would otherwise resurface them.
	 * Group-info updates stay visible, mirroring the backend's blocklist
	 * allowlist.
	 *
	 * TODO: remove once the backend implements proper blocking (dropping the
	 * rejected op's body from the op store instead of only skipping its
	 * notification). */
	private async dropOpsAuthoredWhileBlocked(
		ops: SimplifiedOperation<Payload>[],
		deviceAgents: Record<DeviceId, AgentId>,
	): Promise<SimplifiedOperation<Payload>[]> {
		const agentIds = Array.from(new Set(Object.values(deviceAgents)));
		const entries = await Promise.all(
			agentIds.map(async agentId => {
				const history = Object.values(
					await this.contactsStore.blockHistory(agentId),
				);
				return [
					agentId,
					history.sort((a, b) => a.timestamp - b.timestamp),
				] as const;
			}),
		);
		const histories: Record<AgentId, BlockHistoryEvent[]> = Object.fromEntries(
			entries.filter(([, history]) => history.length > 0),
		);
		if (Object.keys(histories).length === 0) return ops;

		return ops.filter(op => {
			if (op.body?.type === 'Chat' && op.body.payload.type === 'GroupInfo')
				return true;
			if (op.body?.type !== 'Chat' && !op.undecryptable) return true;
			const agentId = deviceAgents[op.header.verifying_key];
			const history = agentId === undefined ? undefined : histories[agentId];
			if (history === undefined) return true;
			return !blockedAt(history, op.header.timestamp);
		});
	}

	/** Profile name of each device that has authored in this chat, for the
	 * devices whose author's profile is known. */
	deviceNames = reactive(async (): Promise<Record<DeviceId, string>> => {
		const deviceAgents = await this.contactsStore.agentsForDevices(
			await this.devices(),
		);
		const profiles = await this.contactsStore.profilesForAgents(
			new Set(Object.values(deviceAgents)),
		);
		const deviceNames: Record<DeviceId, string> = {};
		for (const [deviceId, agentId] of Object.entries(deviceAgents)) {
			const profile = profiles[agentId];
			if (profile) deviceNames[deviceId] = fullName(profile);
		}
		return deviceNames;
	});

	members = reactive(async (): Promise<Array<AgentId>> => {
		const deviceAgents = await this.contactsStore.agentsForDevices(
			await this.devices(),
		);
		return Array.from(new Set(Object.values(deviceAgents)));
	});

	membersProfiles = reactive(async () => {
		const members = await this.members();
		return await this.contactsStore.profilesForAgents(new Set(members));
	});

	orderedMessages = reactive(async () =>
		orderEventsAscending(await this.messages()),
	);

	lastMessage = reactive(async () => {
		const orderedMessages = await this.orderedMessages();
		return orderedMessages.length > 0
			? orderedMessages[orderedMessages.length - 1][1]
			: undefined;
	});

	readMessageHashes = reactive(async () => {
		const myDeviceGroupTopic =
			await this.contactsStore.devicesStore.myDeviceGroupTopic();
		const readHashes: Set<Hash> = new Set();
		const referenced = referencedHashes(await this.causalOps());

		for (const [_, ops] of Object.entries(myDeviceGroupTopic)) {
			for (const op of ops) {
				if (
					op.body?.payload?.type === 'ReadMessages' &&
					chatIdOf(op.body.payload.payload.chat) === this.chatId
				) {
					for (const message of op.body.payload.payload.messages) {
						const hash = referenced[opReferenceKey(message)];
						if (hash !== undefined) readHashes.add(hash);
					}
				}
			}
		}

		return readHashes;
	});

	unreadCount = reactive(async () => {
		const messages = await this.messages();
		const readHashes = await this.readMessageHashes();
		const myDeviceId = await this.contactsStore.myDeviceId();

		let count = 0;
		for (const [hash, message] of Object.entries(messages)) {
			// Only count messages from others (not our own)
			if (message.author !== myDeviceId && !readHashes.has(hash)) {
				count++;
			}
		}
		return count;
	});

	/** Sends the message and resolves with the operation id of the created
	 * message once it is confirmed in the local log. When `replyTo` is set,
	 * the message is sent as a reply to that message's latest known edit. */
	async sendMessage(input: {
		message: string;
		media: OutgoingMedia | null;
		replyTo?: Message | null;
	}): Promise<Hash> {
		// A reply targets the latest known edit of the message, like edits and
		// deletes do. Same staleness concern as `editMessage`: re-resolve from
		// the current map rather than the caller's snapshot.
		let reply: Hash | null = null;
		if (input.replyTo) {
			const fresh =
				(await this.messages())[input.replyTo.hash] ?? input.replyTo;
			reply = currentVersion(fresh).hash;
		}
		return this.client.sendMessage(
			this.chatId,
			input.message,
			input.media,
			reply,
		);
	}

	async markAsRead(messageHashes: Hash[]): Promise<void> {
		await this.client.markMessagesRead(this.chatId, messageHashes);
	}

	async sendReaction(target: Hash, emoji: string | null) {
		await this.client.sendReaction(this.chatId, target, emoji);
	}

	async toggleReaction(message: Message, emoji: string) {
		if (!hasBody(message.content)) return;
		const myAgentId = await this.contactsStore.myAgentId();
		const newEmoji =
			message.content.reactions[myAgentId] === emoji ? null : emoji;
		await this.sendReaction(message.hash, newEmoji);
	}

	async editMessage(message: Message, newText: string): Promise<Hash> {
		// Callers hold a snapshot captured when editing began; re-resolve so an
		// edit that arrived mid-compose is chained from, not forked off.
		const fresh = (await this.messages())[message.hash] ?? message;
		const current = currentVersion(fresh);
		return this.client.editMessage(this.chatId, current.hash, newText);
	}

	async deleteMessageForEveryone(message: Message): Promise<Hash> {
		// Same staleness concern as `editMessage`: the caller's snapshot may
		// predate an edit that arrived since.
		const fresh = (await this.messages())[message.hash] ?? message;
		const current = currentVersion(fresh);
		return this.client.deleteMessageForEveryone(this.chatId, current.hash);
	}

	async deleteMessageForMe(message: Message): Promise<Hash> {
		// The whole message is deleted regardless of which version is shown, so
		// target the original op; the backend tombstones its edit chain.
		return this.client.deleteMessageForMe(this.chatId, message.hash);
	}
}

// Apply each log item to the set of messages incrementally.
//
// `causalOps` is the interleaved list of all operations from all authors in the chat topic.
// It must be ordered so that any partial ordering constraints are upheld, i.e. items
// which reference prior items must appear after them.
//
// It is also assumed that all operations are valid.
type BlockHistoryEvent = { blocked: boolean; timestamp: number };

/** Whether the latest block/unblock event at or before `timestamp` left the
 * agent blocked. `history` must be sorted by ascending timestamp. */
function blockedAt(history: BlockHistoryEvent[], timestamp: number): boolean {
	let blocked = false;
	for (const event of history) {
		if (event.timestamp > timestamp) break;
		blocked = event.blocked;
	}
	return blocked;
}

/** The preaccept operation each copy among `chatOps` was republished from,
 * keyed by the copy's hash. */
function republishedOriginals(
	chatOps: SimplifiedOperation<Payload>[],
	preacceptOps: SimplifiedOperation<Payload>[],
): Record<Hash, SimplifiedOperation<Payload>> {
	const byReference = Object.fromEntries(
		preacceptOps.flatMap(op =>
			op.reference === undefined ? [] : [[opReferenceKey(op.reference), op]],
		),
	);
	const originals: Record<Hash, SimplifiedOperation<Payload>> = {};
	for (const op of chatOps) {
		if (op.reference === undefined) continue;
		const original = byReference[opReferenceKey(op.reference)];
		if (original !== undefined && original.hash !== op.hash) {
			originals[op.hash] = original;
		}
	}
	return originals;
}

const DELIVERY_PROGRESS: MessageDeliveryStatus[] = [
	'sending',
	'mailbox',
	'delivered',
];

function furthestDeliveryStatus(
	a: MessageDeliveryStatus,
	b: MessageDeliveryStatus,
): MessageDeliveryStatus {
	return DELIVERY_PROGRESS.indexOf(a) >= DELIVERY_PROGRESS.indexOf(b) ? a : b;
}

/** `chatOps` and the `preacceptOps` that are not among them by reference. */
export function withPreacceptOps(
	chatOps: SimplifiedOperation<Payload>[],
	preacceptOps: SimplifiedOperation<Payload>[],
): SimplifiedOperation<Payload>[] {
	const republished = new Set(
		chatOps.flatMap(op => (op.reference ? [opReferenceKey(op.reference)] : [])),
	);
	return [
		...chatOps,
		...preacceptOps.filter(
			op =>
				op.reference === undefined ||
				!republished.has(opReferenceKey(op.reference)),
		),
	];
}

/** Reactions go last because they carry no lamport to place them after their
 * target when the authors' clocks disagree. */
export function opsInCausalOrder(
	ops: SimplifiedOperation<Payload>[],
): SimplifiedOperation<Payload>[] {
	const isReaction = (op: SimplifiedOperation<Payload>) =>
		op.body?.type === 'Chat' && op.body.payload.type === 'Reaction';
	const orderable = Object.fromEntries(
		ops
			.filter(op => !isReaction(op))
			.map(op => [
				op.hash,
				{
					op,
					timestamp: op.header.timestamp,
					lamport:
						op.body?.type === 'Chat' && op.body.payload.type === 'Message'
							? (op.body.payload.payload.lamport ?? 0)
							: 0,
					author: op.header.verifying_key,
				},
			]),
	);
	return [
		...orderEventsAscending(orderable).map(([, { op }]) => op),
		...ops.filter(isReaction),
	];
}

function resolvesBefore(
	a: SimplifiedOperation<Payload>,
	b: SimplifiedOperation<Payload>,
): boolean {
	if (a.header.seq_num !== b.header.seq_num) {
		return a.header.seq_num < b.header.seq_num;
	}
	return a.hash < b.hash;
}

/** The operation each reference names. When an operation was published
 * repeatedly, the one with the lowest sequence number and then the lowest
 * hash, as the backend resolves it. */
function referencedHashes(
	ops: SimplifiedOperation<Payload>[],
): Record<string, Hash> {
	const first: Record<string, SimplifiedOperation<Payload>> = {};
	for (const op of ops) {
		if (!op.reference) continue;
		const key = opReferenceKey(op.reference);
		const known = first[key];
		if (known === undefined || resolvesBefore(op, known)) {
			first[key] = op;
		}
	}
	return Object.fromEntries(
		Object.entries(first).map(([key, op]) => [key, op.hash]),
	);
}

export function logsToMessages(
	causalOps: SimplifiedOperation<Payload>[],
	tombstones: Tombstones,
	deviceAgents: Record<DeviceId, AgentId>,
	deviceNames: Record<DeviceId, string>,
): Record<Hash, Message> {
	const messages: Record<Hash, Message | Bodyless> = {};
	// Map of EditMessage -> the target they reference
	const editTargets: Record<Hash, Hash> = {};
	const referenced = referencedHashes(causalOps);
	const resolve = (reference: OpReference): Hash | undefined =>
		referenced[opReferenceKey(reference)];

	const undecryptablePositions = new Set(
		causalOps.filter(op => op.undecryptable).map(op => logPosition(op.header)),
	);

	for (const op of causalOps) {
		const author = op.header.verifying_key;
		const body = op.body;

		if (op.undecryptable && !tombstones[op.hash]) {
			// We can not tell a message from a reaction or an acknowledgement, so a
			// run of undecryptable ops in a log stands for one message.
			const previous = logPosition({
				...op.header,
				seq_num: op.header.seq_num - 1,
			});
			if (!undecryptablePositions.has(previous)) {
				messages[op.hash] = {
					hash: op.hash,
					content: 'undecryptable',
					author,
					logId: op.header.log_id,
					seqNum: op.header.seq_num,
					timestamp: op.header.timestamp,
					lamport: 0,
				};
			}
			continue;
		}

		if (tombstones[op.hash] || !body) {
			// Put a bodyless placeholder for any deleted messages,
			// because we need something in place for the rest of the rendering to work.
			// Later we'll remove these and replace the original message with a proper
			// deleted-for-everyone placeholder if applicable.
			messages[op.hash] = {
				hash: op.hash,
				author,
				logId: op.header.log_id,
				seqNum: op.header.seq_num,
				timestamp: op.header.timestamp,
				lamport: 0,
			};
			continue;
		}
		if (body.type !== 'Chat') continue;

		if (body.payload.type === 'Message') {
			const replyTarget =
				body.payload.payload.reply && resolve(body.payload.payload.reply);
			const quoteHash = replyTarget
				? walkToRoot(replyTarget, editTargets)
				: undefined;
			let replyQuote: MessageReply | undefined;
			if (quoteHash) {
				const replyTarget = messages[quoteHash];
				if (
					replyTarget &&
					isMessage(replyTarget) &&
					hasBody(replyTarget.content)
				) {
					// It's intended that the quoted text is the version of the message at the time of the reply.
					// This works as is only because messages are ordered by lamport and we set this quote while
					// traversing the partial conversation. If replies were resolved during a second pass over the
					// conversation, we might pick up the current edited text instead, so be careful.
					replyQuote = {
						kind: 'content',
						author: replyTarget.author,
						authorName: deviceNames[replyTarget.author],
						text: replyTarget.content.message,
						media: mediaBundleToAttachment(replyTarget.content.media),
						scrollTarget: quoteHash,
					};
				} else if (tombstones[quoteHash] === 'DeletedForMe') {
					replyQuote = {
						kind: 'deleted-for-me',
					};
				} else if (tombstones[quoteHash] === 'DeletedForEveryone') {
					replyQuote = {
						kind: 'deleted',
						author: replyTarget?.author,
						authorName: replyTarget
							? deviceNames[replyTarget.author]
							: undefined,
						scrollTarget: replyTarget ? quoteHash : undefined,
					};
				} else {
					// Reply target was never received by this peer, or was invalid.
					console.warn('Reply target not covered:', quoteHash);
				}
			}
			messages[op.hash] = {
				hash: op.hash,
				content: {
					message: body.payload.payload.message,
					media: body.payload.payload.media,
					reactions: {},
					editHistory: [],
				},
				author,
				logId: op.header.log_id,
				seqNum: op.header.seq_num,
				timestamp: op.header.timestamp,
				lamport: body.payload.payload.lamport ?? 0,
				replyQuote: replyQuote,
			};
		} else if (body.payload.type === 'Reaction') {
			const { emoji } = body.payload.payload;
			const target = resolve(body.payload.payload.target);
			const agent = deviceAgents[author];
			if (
				agent !== undefined &&
				target !== undefined &&
				messages[target] &&
				isMessage(messages[target]) &&
				hasBody(messages[target].content)
			) {
				if (emoji) {
					messages[target].content.reactions[agent] = emoji;
				} else {
					delete messages[target].content.reactions[agent];
				}
			}
		} else if (body.payload.type === 'EditMessage') {
			// TODO(after p2panda-spaces integration): this trusts every edit op in
			// the raw logs and enforces none of the backend's edit-validation
			// rules (`ValidChatOps::validate_edit` in
			// crates/dashchat-node/src/chat/edit.rs): author-only, at most one
			// edit per target resolved by (seq_num, hash), the 24h edit window,
			// and target-must-be-editable. A misbehaving peer's ops would
			// therefore render here. Once p2panda-spaces is integrated the
			// frontend should consume validated logs (or mirror
			// validate_edit) instead.
			const target = resolve(body.payload.payload.target);
			if (target === undefined) continue;
			const root = walkToRoot(target, editTargets);
			if (
				messages[root] &&
				isMessage(messages[root]) &&
				hasBody(messages[root].content)
			) {
				editTargets[op.hash] = target;
				messages[root].content.message = body.payload.payload.message;
				messages[root].content.editHistory.push({
					hash: op.hash,
					text: body.payload.payload.message,
					timestamp: op.header.timestamp,
				});
			}
		} else if (body.payload.type === 'DeleteMessage') {
			const deletes = body.payload.payload.targets
				.map(resolve)
				.filter(hash => hash !== undefined)
				.map(hash => messages[hash])
				.filter(message => message !== undefined);
			if (deletes.length === 0) {
				// The original message was already tombstoned.
				continue;
			}
			const root = deletes.sort(
				(a, b) => a.timestamp - b.timestamp || a.hash.localeCompare(b.hash),
			)[0];
			const tombstoneReason = tombstones[root.hash];
			if (tombstoneReason) {
				if (tombstoneReason === 'DeletedForEveryone') {
					messages[root.hash] = placeholderFor(root);
				} else if (tombstoneReason === 'DeletedForMe') {
					// Just don't include it in the messages map
				}
			}
		}
	}

	// Filter out all bodyless placeholders
	const result: Record<Hash, Message> = {};
	for (const [hash, message] of Object.entries(messages)) {
		if (isMessage(message)) {
			result[hash] = message;
		} else {
			delete result[hash];
		}
	}

	return result;
}

function logPosition(header: SimplifiedHeader): string {
	return `${header.verifying_key}/${header.log_id}/${header.seq_num}`;
}

function walkToRoot(hash: Hash, predecessors: Record<Hash, Hash>): Hash {
	let current = hash;
	while (predecessors[current]) {
		current = predecessors[current];
	}
	return current;
}

/** The placeholder a tombstoned operation renders as, built from its header
 * since its payload is gone. */
function placeholderFor(message: Bodyless): Message {
	return {
		hash: message.hash,
		content: 'deleted-for-everyone',
		author: message.author,
		logId: message.logId,
		seqNum: message.seqNum,
		timestamp: message.timestamp,
		lamport: message.lamport,
	};
}

function currentVersion(message: Message): MessageVersion {
	if (!hasBody(message.content)) {
		return { hash: message.hash, text: '', timestamp: message.timestamp };
	}
	const { editHistory } = message.content;
	if (editHistory.length > 0) {
		return editHistory[editHistory.length - 1];
	}
	return {
		hash: message.hash,
		text: message.content.message,
		timestamp: message.timestamp,
	};
}
