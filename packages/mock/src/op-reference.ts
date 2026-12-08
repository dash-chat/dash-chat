import { HASH_FN_CONTENT_V1 } from 'dash-chat-stores';
import type { Hash, OpReference } from 'dash-chat-stores';

/** Mock operations are never republished, so their hash can stand in for the
 * digest of their reference. */
export function mockOpReference(hash: Hash): OpReference {
	return {
		hash_fn: HASH_FN_CONTENT_V1,
		digest: Array.from(hash, c => c.charCodeAt(0)),
	};
}

export function hashOfMockOpReference(reference: OpReference): Hash {
	return String.fromCharCode(...reference.digest);
}
