import type { EntryBase, MessageCreated } from './chats';
import type { AgentId } from './ids';

export interface GroupInfo {
	name: string;
	description: string | null;
	image: string | null;
}

export interface Member {
	agentId: AgentId;
	isAdmin: boolean;
}

export interface GroupCreated extends EntryBase {
	kind: 'groupCreated';
}

export interface MemberAdded extends EntryBase {
	kind: 'memberAdded';
	member: AgentId;
}

export interface MemberRemoved extends EntryBase {
	kind: 'memberRemoved';
	member: AgentId;
}

export interface MemberLeft extends EntryBase {
	kind: 'memberLeft';
}

export interface MemberPromoted extends EntryBase {
	kind: 'memberPromoted';
	member: AgentId;
}

export interface MemberDemoted extends EntryBase {
	kind: 'memberDemoted';
	member: AgentId;
}

export type GroupControlEntry =
	| GroupCreated
	| MemberAdded
	| MemberRemoved
	| MemberLeft
	| MemberPromoted
	| MemberDemoted;

export type GroupChatEntry = MessageCreated | GroupControlEntry;
