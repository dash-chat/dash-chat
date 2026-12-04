import type { Hash, VerifyingKey } from './types';

/** Names an operation from within a payload. Unlike the operation's hash, it
 * still names the operation after it is republished into another log. */
export interface OpReference {
	hash_fn: number;
	digest: number[];
}

/** `hash_fn` of a reference whose digest covers the operation's author,
 * timestamp and plaintext payload: `HashFnId::ContentV1` in the node. */
export const HASH_FN_CONTENT_V1 = 1;

export function opReferenceKey(reference: OpReference): string {
	return `${reference.hash_fn}:${reference.digest.join(',')}`;
}

export interface SimplifiedOperation<B> {
	hash: Hash;
	header: SimplifiedHeader;
	body: B | undefined;
	/** What payloads name this operation by. Kept when the body is deleted;
	 * absent for an operation the node has not processed. */
	reference?: OpReference;
	/** Set when the operation has a payload, which does not decrypt. */
	undecryptable?: boolean;
}

export interface SimplifiedHeader {
	/// Author of this operation.
	verifying_key: VerifyingKey;

	/// Milliseconds since the Unix epoch (suitable for `new Date(ms)`).
	timestamp: number;

	/// Number of operations this author has published to this log, begins with 0 and is always
	/// incremented by 1 with each new operation by the same author.
	seq_num: number;

	/// Hash of the previous operation of the same author and log. Can be omitted if first
	/// operation in log.
	backlink: Hash | undefined;

	/// List of hashes of the operations we refer to as the "previous" ones. These are operations
	/// from other authors. Can be left empty if no partial ordering is required or no other
	/// author has been observed yet.
	previous: Array<Hash>;

	topic_id: Hash;

	/// The log this operation belongs to, which mailbox sync state is keyed by.
	log_id: Hash;

	/// p2panda-auth group-control extension. Present on operations that author a group action
	/// (Create / Add / Remove / Promote / Demote) instead of a chat payload body.
	auth?: GroupsArgs;
}

export type AuthGroupMember =
	| { Individual: VerifyingKey }
	| { Group: VerifyingKey };

/// `Access<()>` from p2panda-auth. The chat-list summary only inspects the action discriminant,
/// so the inner shape is opaque here.
export type GroupAccess = unknown;

export type GroupAction =
	| { Create: { initial_members: Array<[AuthGroupMember, GroupAccess]> } }
	| { Add: { member: AuthGroupMember; access: GroupAccess } }
	| { Remove: { member: AuthGroupMember } }
	| { Promote: { member: AuthGroupMember; access: GroupAccess } }
	| { Demote: { member: AuthGroupMember; access: GroupAccess } };

export interface GroupsArgs {
	group_id: VerifyingKey;
	action: GroupAction;
	dependencies: Hash[];
}
