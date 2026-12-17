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
