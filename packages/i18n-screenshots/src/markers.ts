/** The invisible characters a key is written in after its string: an edge on
 * each side of a run of the two bits. */
export const MARKER = { edge: '⁠', bits: ['‌', '‍'], bitsPerChar: 7 };

/** The invisible encoding of the message `key`, to follow its text. */
export function keyMarker(key: string): string {
	const bits = [...key]
		.map(char =>
			char.charCodeAt(0).toString(2).padStart(MARKER.bitsPerChar, '0'),
		)
		.join('');
	const marker = [...bits].map(bit => MARKER.bits[Number(bit)]).join('');
	return `${MARKER.edge}${marker}${MARKER.edge}`;
}
