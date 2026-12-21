import type { ChatEntryHeader, Message } from './chats';
import type { AgentId } from './ids';

export interface GroupInfo {
	name: string;
	description: string | undefined;
	image: string | undefined;
}

export interface Member {
	agentId: AgentId;
	isAdmin: boolean;
}

export interface GroupCreated extends ChatEntryHeader {
	kind: 'groupCreated';
}

export interface MemberAdded extends ChatEntryHeader {
	kind: 'memberAdded';
	member: AgentId;
}

export interface MemberRemoved extends ChatEntryHeader {
	kind: 'memberRemoved';
	member: AgentId;
}

export interface MemberLeft extends ChatEntryHeader {
	kind: 'memberLeft';
}

export interface MemberPromoted extends ChatEntryHeader {
	kind: 'memberPromoted';
	member: AgentId;
}

export interface MemberDemoted extends ChatEntryHeader {
	kind: 'memberDemoted';
	member: AgentId;
}

export type GroupEntry =
	| GroupCreated
	| MemberAdded
	| MemberRemoved
	| MemberLeft
	| MemberPromoted
	| MemberDemoted;

export type GroupChatEntry = Message | GroupEntry;
