import type { OpReference } from '../p2panda/simplified-types';
import type { Hash } from '../p2panda/types';

/** Mock operations are never republished, so their hash can stand in for the
 * digest of their reference. */
export function mockOpReference(hash: Hash): OpReference {
	return { hash_fn: 1, digest: Array.from(hash, c => c.charCodeAt(0)) };
}

export function hashOfMockOpReference(reference: OpReference): Hash {
	return String.fromCharCode(...reference.digest);
}
