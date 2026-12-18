import blakejs from 'blakejs';
import {
	type AgentId,
	type AllMailboxesConnectionState,
	type AuthGroupMember,
	type ChatId,
	type ChatPayload,
	type ColorSchemePreference,
	type DeviceGroupPayload,
	type DeviceId,
	type GroupAction,
	type GroupInfo,
	type GroupMember,
	type GroupsArgs,
	type Hash,
	type LanBlocked,
	type MailboxConnectionHealth,
	type MediaBundle,
	type MessageAcks,
	type OperationSyncState,
	type Payload,
	type Profile,
	type Settings,
	type SimplifiedOperation,
	type SystemEvent,
	type Tombstones,
	type TopicId,
	chatIdOf,
	chatRefOf,
	directChatIdOf,
	mailboxLogKey,
} from 'dash-chat-stores';
import type { WifiNetwork } from 'tauri-plugin-wifi-api';

import { hashOfMockOpReference, mockOpReference } from './op-reference';

export interface Person {
	agentId: AgentId;
	deviceId: DeviceId;
}

/** The person whose device the mock backend is, and the topics only that
 * device has. */
export interface Me extends Person {
	deviceGroupTopic: TopicId;
	inboxTopic: TopicId;
}

type Operation = SimplifiedOperation<Payload>;
type Logs = Map<TopicId, Map<DeviceId, Operation[]>>;

// Far future: a success or failure before the page's last resume would read
// as unproven rather than as the state it stands for.
const AFTER_ANY_RESUME = '9999-01-01T00:00:00Z';

export const MOCK_MAILBOX_UP: MailboxConnectionHealth = {
	status: 'Active',
	consecutive_errors: 0,
	next_poll_in_ms: 5000,
	last_success_at: AFTER_ANY_RESUME,
	last_error: null,
};

export const MOCK_MAILBOX_UNCONFIRMED: MailboxConnectionHealth = {
	...MOCK_MAILBOX_UP,
	last_success_at: null,
};

export const MOCK_MAILBOX_DOWN: MailboxConnectionHealth = {
	status: 'Stopped',
	consecutive_errors: 10,
	next_poll_in_ms: 5000,
	last_success_at: null,
	last_error: { at: AFTER_ANY_RESUME, message: 'unreachable' },
};

export const NO_WIFI_NETWORK: WifiNetwork = {
	ssid: '',
	address: '',
	prefixLength: 0,
};

export const MOCK_WIFI_NETWORK: WifiNetwork = {
	ssid: '',
	address: '192.168.1.20',
	prefixLength: 24,
};

/** What the mock backend reports about the world outside the device. */
export interface World {
	mailboxes: AllMailboxesConnectionState;
	onlinePeers: AgentId[];
	operationsReachMailboxes: boolean;
	/** What other people's devices have acknowledged receiving, per author. */
	messageAcks: MessageAcks;
	/** How multicast to the LAN is refused, if it is. */
	lanBlocked: LanBlocked | null;
	/** The Wi-Fi network the device is on, with or without internet. */
	wifiNetwork: WifiNetwork;
	/** Whether Android's Local Network permission is granted. */
	localNetworkPermissionGranted: boolean;
	/** Whether photos, files and voice notes fail to load. */
	mediaMissing: boolean;
	/** Whether this is a build with nowhere to send error reports to. */
	reportingUnavailable: boolean;
}

// How Tauri puts a channel in the arguments of a command.
const CHANNEL_PREFIX = '__CHANNEL__:';

const CLOUD_MAILBOX = 'mock-cloud-mailbox';
const localMailbox = (index: number) => `mock-local-mailbox-${index}`;

/** Where what the backend sends without being asked goes: the page it is the
 * backend of. */
export interface Outbox {
	event(name: string, payload: unknown): void;
	/** A value of a stream the page subscribed to on `channel`. */
	stream(channel: number, index: number, value: unknown): void;
}

interface Stream {
	command: string;
	args: Record<string, unknown>;
	channel: number;
	sent: string[];
}

function hash(value: unknown): Hash {
	return blakejs.blake2bHex(JSON.stringify(value));
}

/** Append to `log`, the one `logId` names among the author's in the topic,
 * the operation `written` describes. */
function append(
	log: Operation[],
	logId: Hash,
	written: {
		author: DeviceId;
		topic: TopicId;
		body: Payload | undefined;
		timestamp: number;
		auth?: GroupsArgs;
		undecryptable?: boolean;
	},
): Operation {
	const previous = log.at(-1);
	const header = {
		backlink: previous?.hash,
		previous: [],
		verifying_key: written.author,
		seq_num: previous === undefined ? 0 : previous.header.seq_num + 1,
		timestamp: written.timestamp,
		topic_id: written.topic,
		log_id: logId,
		auth: written.auth,
	};
	const headerHash = hash(header);
	const operation: Operation = {
		body: written.body,
		hash: headerHash,
		header,
		reference: mockOpReference(headerHash),
		undecryptable: written.undecryptable,
	};
	log.push(operation);
	return operation;
}

function individual(person: Person): AuthGroupMember {
	return { Individual: person.deviceId };
}

/** A stand-in for the app's backend, at the boundary the app reaches it
 * through: it answers the commands the app invokes, feeds the streams it
 * subscribes to, and emits the events it listens for. Everything is held in
 * memory, and it starts as a device nobody has set up. */
export class MockBackend {
	readonly me: Me;
	private people: Person[];
	private logs: Logs = new Map();
	private controlLogs: Logs = new Map();
	private profiles = new Map<AgentId, Profile>();
	private groupMembers = new Map<ChatId, GroupMember[]>();
	private streams = new Map<number, Stream>();
	private failures = new Map<string, string | undefined>();
	private answered = new Map<string, unknown>();
	private settings: Settings = {
		qr_color: null,
		local_mailbox_enabled: false,
		p2p_enabled: true,
		notifications_enabled: false,
		background_mode_enabled: false,
		developer_mode_enabled: false,
	};
	private colorSchemePreference: ColorSchemePreference = 'system';
	world: World = {
		mailboxes: { cloudMailbox: MOCK_MAILBOX_UP, localMailboxes: [] },
		onlinePeers: [],
		operationsReachMailboxes: true,
		messageAcks: {},
		lanBlocked: null,
		wifiNetwork: MOCK_WIFI_NETWORK,
		localNetworkPermissionGranted: true,
		mediaMissing: false,
		reportingUnavailable: false,
	};
	outbox: Outbox = { event: () => {}, stream: () => {} };

	/** The device of `me`, which can tell which device is whose among
	 * `people`: the real one learns that from the network. */
	constructor(me: Me, people: Person[]) {
		this.me = me;
		this.people = people;
	}

	setWorld(changes: Partial<World>): void {
		Object.assign(this.world, changes);
		if (changes.messageAcks !== undefined) {
			for (const topic of this.logs.keys()) {
				this.emit({
					type: 'MessageAcks',
					payload: { chat: chatRefOf(topic), acks: changes.messageAcks },
				});
			}
		}
		this.feedStreams();
	}

	/** Have `command`, as the app spells it, fail from now on: with an error
	 * of `kind`, for the ones the UI tells apart. */
	fails(command: string, kind?: string): void {
		this.failures.set(command, kind);
	}

	/** Have `command` answer `answer` from now on. */
	answers(command: string, answer: unknown): void {
		this.answered.set(command, answer);
	}

	setSettings(changes: Partial<Settings>): void {
		Object.assign(this.settings, changes);
		this.outbox.event('settings://updated', { ...this.settings });
		this.feedStreams();
	}

	/** Write an operation to `topic` as `author`, resolving to its hash. */
	write(
		author: DeviceId,
		topic: TopicId,
		body: Payload | undefined,
		timestamp = Date.now(),
		undecryptable = false,
	): Hash {
		const operation = append(
			this.logOf(topic, author),
			`mock-message-log:${topic}`,
			{ author, topic, body, timestamp, undecryptable },
		);
		this.outbox.event('p2panda://new-operation', operation);
		this.emitTombstonesOf(operation);
		if (body?.type === 'Chat' && body.payload.type === 'GroupInfo') {
			this.outbox.event('dashchat://update/group-info', topic);
		}
		this.feedStreams();
		return operation.hash;
	}

	/** Write a chat operation as `author`'s device, resolving to its hash. */
	chatOperation(
		author: DeviceId,
		chatId: ChatId,
		payload: ChatPayload,
		timestamp?: number,
	): Hash {
		return this.write(author, chatId, { type: 'Chat', payload }, timestamp);
	}

	textMessage(
		author: Person,
		chatId: ChatId,
		message: string,
		timestamp?: number,
		{ media = null, reply }: { media?: MediaBundle | null; reply?: Hash } = {},
	): Hash {
		return this.chatOperation(
			author.deviceId,
			chatId,
			{
				type: 'Message',
				payload: {
					message,
					media,
					reply: reply ? mockOpReference(reply) : undefined,
				},
			},
			timestamp,
		);
	}

	react(
		author: Person,
		chatId: ChatId,
		target: Hash,
		emoji: string,
		timestamp?: number,
	): Hash {
		return this.chatOperation(
			author.deviceId,
			chatId,
			{ type: 'Reaction', payload: { emoji, target: mockOpReference(target) } },
			timestamp,
		);
	}

	/** Correct `target`, a message or an edit of it, to `message`. */
	editMessage(
		author: Person,
		chatId: ChatId,
		target: Hash,
		message: string,
		timestamp?: number,
	): Hash {
		return this.chatOperation(
			author.deviceId,
			chatId,
			{
				type: 'EditMessage',
				payload: { message, target: mockOpReference(target) },
			},
			timestamp,
		);
	}

	/** Delete a message and its edits, all of `hashes`, for everyone. */
	deleteForEveryone(
		author: Person,
		chatId: ChatId,
		hashes: Hash[],
		timestamp?: number,
	): Hash {
		return this.chatOperation(
			author.deviceId,
			chatId,
			{
				type: 'DeleteMessage',
				payload: { targets: hashes.map(mockOpReference) },
			},
			timestamp,
		);
	}

	/** Write a chat operation of `author`'s that this device cannot decrypt. */
	undecryptableOperation(
		author: Person,
		chatId: ChatId,
		timestamp?: number,
	): Hash {
		return this.write(author.deviceId, chatId, undefined, timestamp, true);
	}

	/** Write an operation of mine to my device group: who I added, blocked… */
	deviceGroupOperation(payload: DeviceGroupPayload, timestamp?: number): Hash {
		return this.write(
			this.me.deviceId,
			this.me.deviceGroupTopic,
			{ type: 'DeviceGroupPayload', payload },
			timestamp,
		);
	}

	addContact(person: Person, timestamp?: number): Hash {
		return this.deviceGroupOperation(
			{
				type: 'AddContact',
				payload: {
					agent_id: person.agentId,
					direct_chat_topic_id: directChatIdOf(person.deviceId),
					device_pubkey: person.deviceId,
				},
			},
			timestamp,
		);
	}

	block(person: Person, timestamp?: number): Hash {
		return this.deviceGroupOperation(
			{ type: 'BlockAgent', payload: person.agentId },
			timestamp,
		);
	}

	unblock(person: Person, timestamp?: number): Hash {
		return this.deviceGroupOperation(
			{ type: 'UnblockAgent', payload: person.agentId },
			timestamp,
		);
	}

	report(person: Person, timestamp?: number): Hash {
		return this.deviceGroupOperation(
			{
				type: 'ReportContact',
				payload: { agent_id: person.agentId, device_ids: [], mailbox_ids: [] },
			},
			timestamp,
		);
	}

	/** Hold `profile` as the newest one of `person`. */
	setProfile(person: Person, profile: Profile): void {
		this.profiles.set(person.agentId, profile);
		this.emit({
			type: 'ProfileChanged',
			payload: { device_id: person.deviceId, agent_id: person.agentId },
		});
	}

	/** Write a group-control operation to the control log of the group
	 * `chatId` as `author`: creating it, adding or removing a member, promoting
	 * or demoting one. */
	groupOperation(
		chatId: ChatId,
		author: Person,
		action: GroupAction,
		timestamp = Date.now(),
	): Hash {
		const operation = append(
			this.logOf(chatId, author.deviceId, this.controlLogs),
			`mock-control-log:${chatId}`,
			{
				author: author.deviceId,
				topic: chatId,
				body: undefined,
				timestamp,
				auth: { group_id: chatId, action, dependencies: [] },
			},
		);
		this.emit({ type: 'GroupMembersChanged', payload: { chat_id: chatId } });
		return operation.hash;
	}

	/** Create the group `chatId` as `creator`, with `members` in it from the
	 * start: the creator among them. */
	createGroup(
		chatId: ChatId,
		creator: Person,
		members: Person[],
		timestamp?: number,
	): Hash {
		return this.groupOperation(
			chatId,
			creator,
			{
				Create: {
					initial_members: members.map(member => [individual(member), null]),
				},
			},
			timestamp,
		);
	}

	addToGroup(
		chatId: ChatId,
		by: Person,
		member: Person,
		timestamp?: number,
	): Hash {
		return this.groupOperation(
			chatId,
			by,
			{ Add: { member: individual(member), access: null } },
			timestamp,
		);
	}

	/** Take `member` out of the group `chatId`: `by` themselves when they
	 * leave. */
	removeFromGroup(
		chatId: ChatId,
		by: Person,
		member: Person,
		timestamp?: number,
	): Hash {
		return this.groupOperation(
			chatId,
			by,
			{ Remove: { member: individual(member) } },
			timestamp,
		);
	}

	/** Make `member` an admin of the group `chatId`. */
	promote(
		chatId: ChatId,
		by: Person,
		member: Person,
		timestamp?: number,
	): Hash {
		return this.groupOperation(
			chatId,
			by,
			{ Promote: { member: individual(member), access: null } },
			timestamp,
		);
	}

	/** Make `member` no longer an admin of the group `chatId`. */
	demote(chatId: ChatId, by: Person, member: Person, timestamp?: number): Hash {
		return this.groupOperation(
			chatId,
			by,
			{ Demote: { member: individual(member), access: null } },
			timestamp,
		);
	}

	/** Name the group `chatId` and say who is in it now. */
	describeGroup(
		chatId: ChatId,
		name: string,
		members: Person[],
		admins: Person[],
		timestamp?: number,
	): void {
		this.chatOperation(
			admins[0].deviceId,
			chatId,
			{
				type: 'GroupInfo',
				payload: { name, description: undefined, image: undefined },
			},
			timestamp,
		);
		this.setGroupMembers(
			chatId,
			members.map(member => ({
				agentId: member.agentId,
				deviceIds: [member.deviceId],
				isAdmin: admins.includes(member),
			})),
		);
	}

	setGroupMembers(chatId: ChatId, members: GroupMember[]): void {
		const isNew = !this.groupMembers.has(chatId);
		this.groupMembers.set(chatId, members);
		this.emit({
			type: isNew ? 'GroupChatAdded' : 'GroupMembersChanged',
			payload: { chat_id: chatId },
		});
	}

	/** Answer `command`, the way the real backend would, or throw what it
	 * would fail with. */
	handle(command: string, args: Record<string, unknown> = {}): unknown {
		if (this.failures.has(command)) {
			const kind = this.failures.get(command);
			throw kind === undefined ? new Error('mock failure') : { kind };
		}
		if (this.answered.has(command)) return this.answered.get(command);
		if (typeof args.onEvent === 'string') {
			return this.subscribe(
				command,
				args,
				Number(args.onEvent.slice(CHANNEL_PREFIX.length)),
			);
		}
		const me = this.me.deviceId;
		switch (command) {
			case 'plugin:app|version':
				return 'preview';
			case 'plugin:network-interfaces|check_permissions':
				return {
					localNetwork: this.world.localNetworkPermissionGranted
						? 'granted'
						: 'denied',
				};
			case 'plugin:resources|close':
				this.streams.delete(args.rid as number);
				return undefined;
			case 'plugin:system-theme|get_color_scheme_preference':
				return this.colorSchemePreference;
			case 'plugin:system-theme|set_color_scheme_preference':
				this.colorSchemePreference = args.scheme as ColorSchemePreference;
				this.outbox.event('system-theme://changed', args.scheme);
				return undefined;

			case 'get_log':
				return this.logOf(args.topicId as TopicId, args.author as DeviceId);
			case 'get_authors':
				return [...(this.logs.get(args.topicId as TopicId)?.keys() ?? [])];
			case 'get_preaccept_ops':
				return [];

			case 'my_agent_id':
				return this.me.agentId;
			case 'my_device_id':
				return me;
			case 'my_device_group_topic':
				return this.me.deviceGroupTopic;
			case 'active_inbox_topics':
				return [this.me.inboxTopic];
			case 'agent_for_device':
				return this.agentFor(args.devicePubkey as DeviceId) ?? null;
			case 'get_profile':
				return this.profiles.get(args.agentId as AgentId) ?? null;
			case 'set_profile':
				this.setProfile(this.me, args.profile as Profile);
				return undefined;
			case 'create_contact_code':
				return btoa(
					String.fromCharCode(...crypto.getRandomValues(new Uint8Array(45))),
				);
			case 'add_contact':
				return { kind: 'NewRequest', chatId: directChatIdOf(me) };
			case 'accept_contact': {
				const agentId = args.agentId as AgentId;
				const peer = this.deviceOf(agentId);
				if (peer === undefined) {
					throw new Error(`No known device for agent ${agentId}`);
				}
				this.deviceGroupOperation({
					type: 'AddContact',
					payload: {
						agent_id: agentId,
						direct_chat_topic_id: directChatIdOf(peer),
						device_pubkey: peer,
					},
				});
				return directChatIdOf(peer);
			}
			case 'block_contact':
				this.deviceGroupOperation({
					type: 'BlockAgent',
					payload: args.agentId as AgentId,
				});
				return undefined;
			case 'unblock_contact':
				this.deviceGroupOperation({
					type: 'UnblockAgent',
					payload: args.agentId as AgentId,
				});
				return undefined;
			case 'report_contact':
				this.deviceGroupOperation({
					type: 'ReportContact',
					payload: {
						agent_id: args.agentId as AgentId,
						device_ids: [],
						mailbox_ids: [],
					},
				});
				return undefined;

			case 'create_group': {
				const chatId = hash([Date.now(), Math.random()]);
				this.setGroupMembers(chatId, []);
				return chatId;
			}
			case 'get_group_chats':
				return [...this.groupMembers.keys()];
			case 'get_group_members':
				return this.groupMembers.get(args.chatId as ChatId) ?? [];
			case 'get_group_control_log':
				return [
					...(this.controlLogs.get(args.chatId as ChatId)?.values() ?? []),
				].flat();
			case 'get_timeline_page':
				return this.timelinePage(
					args.chatId as ChatId,
					args.before as number | null,
					args.limit as number,
				);
			case 'get_group_info':
				return this.groupInfo(args.chatId as ChatId);
			case 'set_group_info':
				this.writeToChat(args.chatId as ChatId, {
					type: 'GroupInfo',
					payload: args.info as GroupInfo,
				});
				return undefined;

			case 'send_message':
				return this.writeToChat(args.chatId as ChatId, {
					type: 'Message',
					payload: {
						message: args.message as string,
						media: null,
						reply: args.reply ? mockOpReference(args.reply as Hash) : undefined,
					},
				});
			case 'send_reaction':
				this.writeToChat(args.chatId as ChatId, {
					type: 'Reaction',
					payload: {
						emoji: args.emoji as string | null,
						target: mockOpReference(args.target as Hash),
					},
				});
				return undefined;
			case 'edit_message':
				return this.writeToChat(args.chatId as ChatId, {
					type: 'EditMessage',
					payload: {
						message: args.message as string,
						target: mockOpReference(args.editHash as Hash),
					},
				});
			case 'delete_message':
				return this.writeToChat(args.chatId as ChatId, {
					type: 'DeleteMessage',
					payload: {
						targets: this.myEditChain(
							args.chatId as ChatId,
							args.targetHash as Hash,
						).map(mockOpReference),
					},
				});
			case 'delete_message_for_me': {
				const chatId = args.chatId as ChatId;
				// The store passes the original message's hash, but whichever
				// version is pointed at, it is the original that is referenced.
				const messageHash = this.myEditChain(
					chatId,
					args.targetHash as Hash,
				).at(-1) as Hash;
				return this.deviceGroupOperation({
					type: 'DeleteForMe',
					payload: {
						chat: chatRefOf(chatId),
						message: mockOpReference(messageHash),
					},
				});
			}
			case 'get_tombstones':
				return this.tombstonesOf(args.chatId as ChatId);
			case 'get_message_acks':
				return this.world.messageAcks;

			case 'get_settings':
				return { ...this.settings };
			case 'set_setting':
				this.setSettings({ [args.key as string]: args.value });
				return undefined;
			case 'set_local_mailbox_enabled':
				this.setSettings({ local_mailbox_enabled: args.enabled as boolean });
				return undefined;

			default:
				return undefined;
		}
	}

	private logOf(
		topic: TopicId,
		author: DeviceId,
		logs = this.logs,
	): Operation[] {
		let authors = logs.get(topic);
		if (authors === undefined) {
			authors = new Map();
			logs.set(topic, authors);
		}
		let log = authors.get(author);
		if (log === undefined) {
			log = [];
			authors.set(author, log);
		}
		return log;
	}

	/** The newest `limit` entries of the group chat's timeline, its messages
	 * and its control events, written before `before`: and with them the ones
	 * written when the oldest of them was. */
	private timelinePage(
		chatId: ChatId,
		before: number | null,
		limit: number,
	): {
		entries: Array<{
			kind: 'message' | 'control';
			hash: Hash;
			timestamp: number;
		}>;
		hasOlder: boolean;
	} {
		const messages = this.operationsOf(chatId)
			.filter(
				({ body }) => body?.type === 'Chat' && body.payload.type === 'Message',
			)
			.map(({ hash, header }) => ({
				kind: 'message' as const,
				hash,
				timestamp: header.timestamp,
			}));
		const controlEvents = [...(this.controlLogs.get(chatId)?.values() ?? [])]
			.flat()
			.map(({ hash, header }) => ({
				kind: 'control' as const,
				hash,
				timestamp: header.timestamp,
			}));
		const entries = [...messages, ...controlEvents]
			.filter(entry => before === null || entry.timestamp < before)
			.sort(
				(a, b) => a.timestamp - b.timestamp || a.hash.localeCompare(b.hash),
			);
		let start = Math.max(entries.length - limit, 0);
		while (
			start > 0 &&
			entries[start - 1].timestamp === entries[start].timestamp
		) {
			start--;
		}
		return { entries: entries.slice(start), hasOlder: start > 0 };
	}

	private operationsOf(topic: TopicId): Operation[] {
		return [...(this.logs.get(topic)?.values() ?? [])].flat();
	}

	private groupInfo(chatId: ChatId): GroupInfo | null {
		let latest:
			| { info: GroupInfo; timestamp: number; seqNum: number }
			| undefined;
		for (const { body, header } of this.operationsOf(chatId)) {
			if (body?.type !== 'Chat' || body.payload.type !== 'GroupInfo') continue;
			if (
				latest === undefined ||
				header.timestamp > latest.timestamp ||
				(header.timestamp === latest.timestamp &&
					header.seq_num > latest.seqNum)
			) {
				latest = {
					info: body.payload.payload,
					timestamp: header.timestamp,
					seqNum: header.seq_num,
				};
			}
		}
		return latest?.info ?? null;
	}

	private writeToChat(chatId: ChatId, payload: ChatPayload): Hash {
		return this.chatOperation(this.me.deviceId, chatId, payload);
	}

	private agentFor(device: DeviceId): AgentId | undefined {
		return [this.me, ...this.people].find(person => person.deviceId === device)
			?.agentId;
	}

	private deviceOf(agent: AgentId): DeviceId | undefined {
		return this.people.find(person => person.agentId === agent)?.deviceId;
	}

	/** `target` and what it edits, back to the original message: a delete
	 * covers the whole chain. */
	private myEditChain(chatId: ChatId, target: Hash): Hash[] {
		const log = this.logOf(chatId, this.me.deviceId);
		const chain = [target];
		for (;;) {
			const body = log.find(operation => operation.hash === chain.at(-1))?.body;
			if (body?.type !== 'Chat' || body.payload.type !== 'EditMessage') {
				return chain;
			}
			chain.push(hashOfMockOpReference(body.payload.payload.target));
		}
	}

	/** `root` and every edit that points at it, however indirectly. */
	private editsOf(chatId: ChatId, root: Hash): Hash[] {
		const closure = [root];
		for (const operation of this.operationsOf(chatId)) {
			const body = operation.body;
			if (
				body?.type === 'Chat' &&
				body.payload.type === 'EditMessage' &&
				closure.includes(hashOfMockOpReference(body.payload.payload.target))
			) {
				closure.push(operation.hash);
			}
		}
		return closure;
	}

	private tombstonesOf(chatId: ChatId): Tombstones {
		const tombstones: Tombstones = {};
		for (const { body } of this.operationsOf(chatId)) {
			if (body?.type === 'Chat' && body.payload.type === 'DeleteMessage') {
				for (const deleted of body.payload.payload.targets) {
					tombstones[hashOfMockOpReference(deleted)] = 'DeletedForEveryone';
				}
			}
		}
		for (const { body } of this.operationsOf(this.me.deviceGroupTopic)) {
			if (
				body?.type === 'DeviceGroupPayload' &&
				body.payload.type === 'DeleteForMe' &&
				chatIdOf(body.payload.payload.chat) === chatId
			) {
				for (const deleted of this.editsOf(
					chatId,
					hashOfMockOpReference(body.payload.payload.message),
				)) {
					tombstones[deleted] = 'DeletedForMe';
				}
			}
		}
		return tombstones;
	}

	private emitTombstonesOf({ body, header }: Operation): void {
		if (body?.type === 'Chat' && body.payload.type === 'DeleteMessage') {
			this.emit({
				type: 'Tombstones',
				payload: {
					chat: chatRefOf(header.topic_id),
					hashes: body.payload.payload.targets.map(hashOfMockOpReference),
					reason: 'DeletedForEveryone',
				},
			});
		}
		if (
			body?.type === 'DeviceGroupPayload' &&
			body.payload.type === 'DeleteForMe'
		) {
			const { chat, message } = body.payload.payload;
			const chatId = chatIdOf(chat);
			this.emit({
				type: 'Tombstones',
				payload: {
					chat,
					hashes: this.editsOf(chatId, hashOfMockOpReference(message)),
					reason: 'DeletedForMe',
				},
			});
		}
	}

	private emit(event: SystemEvent): void {
		this.outbox.event('dashchat://system-event', event);
	}

	private subscribe(
		command: string,
		args: Record<string, unknown>,
		channel: number,
	): number {
		const rid = Math.max(0, ...this.streams.keys()) + 1;
		this.streams.set(rid, { command, args, channel, sent: [] });
		this.feedStreams();
		return rid;
	}

	/** Send each stream its value, where it is not the one it last got. */
	private feedStreams(): void {
		for (const stream of this.streams.values()) {
			const value = JSON.stringify(this.streamed(stream.command, stream.args));
			if (stream.sent.at(-1) === value) continue;
			this.outbox.stream(stream.channel, stream.sent.length, JSON.parse(value));
			stream.sent.push(value);
		}
	}

	private streamed(command: string, args: Record<string, unknown>): unknown {
		const { cloudMailbox, localMailboxes } = this.world.mailboxes;
		const mailboxIds = [
			...(cloudMailbox === null ? [] : [CLOUD_MAILBOX]),
			...localMailboxes.map((_, index) => localMailbox(index)),
		];
		switch (command) {
			case 'mailbox_subscribe_active_ids':
			case 'mailbox_subscribe_all_ids':
				return mailboxIds;
			case 'mailbox_subscribe_cloud_id':
				return cloudMailbox === null ? null : CLOUD_MAILBOX;
			case 'mailbox_subscribe_connection_state':
				return args.mailboxId === CLOUD_MAILBOX
					? cloudMailbox
					: localMailboxes.find(
							(_, index) => localMailbox(index) === args.mailboxId,
						);
			case 'mailbox_subscribe_sync_state':
				return args.mailboxId === CLOUD_MAILBOX &&
					this.world.operationsReachMailboxes
					? this.everythingWritten()
					: {};
			case 'subscribe_to_online_peers':
				return this.world.onlinePeers.map(agent => this.deviceOf(agent));
			case 'subscribe_to_lan_multicast_blocked':
				return this.world.lanBlocked;
			case 'plugin:wifi|subscribe_to_network':
				return this.world.wifiNetwork;
			default:
				return null;
		}
	}

	private everythingWritten(): OperationSyncState {
		const written: OperationSyncState = {};
		for (const [topic, authors] of this.logs) {
			written[topic] = {};
			for (const [author, log] of authors) {
				if (log.length === 0) continue;
				const logKey = mailboxLogKey(author, log[0].header.log_id);
				written[topic][logKey] = log.length - 1;
			}
		}
		return written;
	}
}
