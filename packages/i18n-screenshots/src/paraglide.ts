import type { Plugin } from 'vite';

import { keyMarker } from './markers.ts';

const MESSAGE_MODULE = /\/paraglide\/messages\/(?!_index\.js)[^/]+\.js$/;
const EXPORTED_UNDER_ITS_ID = /^export const (\w+) =/m;
const EXPORTED_UNDER_ITS_KEY = /export \{ (\w+) as "([^"]+)" \}/;

/** The id a message module compiles its message under, and the key it
 * exports it as. */
function exportedMessage(
	code: string,
): { messageId: string; key: string } | undefined {
	const underItsKey = code.match(EXPORTED_UNDER_ITS_KEY);
	if (underItsKey !== null) {
		return { messageId: underItsKey[1], key: underItsKey[2] };
	}
	const underItsId = code.match(EXPORTED_UNDER_ITS_ID);
	if (underItsId !== null) {
		return { messageId: underItsId[1], key: underItsId[1] };
	}
	return undefined;
}

/** A Vite plugin having every message Paraglide compiles end, in `locale`, in
 * the invisible marker of its key: whatever the app then shows says which
 * string it is. It relies on the shape of Paraglide 2's compiled messages, one
 * module per message with a `const <locale>_<id>` for each locale, exported as
 * `export const <key>` or, where the key is no identifier, as
 * `export { <id> as "<key>" }`, and fails the build when one is not. */
export function markParaglideMessages(locale = 'en'): Plugin {
	const localePrefix = `${locale.replaceAll('-', '_')}_`;
	return {
		name: 'mark-paraglide-messages',
		transform(code, id) {
			if (!MESSAGE_MODULE.test(id)) return undefined;
			const exported = exportedMessage(code);
			const inLocale = `${localePrefix}${exported?.messageId}`;
			if (exported === undefined || !code.includes(`const ${inLocale} =`)) {
				throw new Error(`Not a Paraglide message module of ${locale}: ${id}`);
			}
			return [
				code.replace(`const ${inLocale} =`, `const ${inLocale}_unmarked =`),
				`const ${inLocale} = inputs => ${inLocale}_unmarked(inputs) + ${JSON.stringify(keyMarker(exported.key))};`,
			].join('\n');
		},
	};
}
