import blakejs from 'blakejs';
import type { Hash, MediaMetadata } from 'dash-chat-stores';

/** The hash of a blob made of nothing but what describes it: each piece of
 * media gets one of its own. */
function hashOf(description: unknown): Hash {
	return blakejs.blake2bHex(JSON.stringify(description), undefined, 32);
}

export function photo(name: string): MediaMetadata {
	return {
		kind: 'Photo',
		name,
		mime_type: 'image/jpeg',
		size: 300_000,
		width: 1200,
		height: 900,
		hash: hashOf(['Photo', name]),
	};
}

export function file(
	name: string,
	mimeType: string,
	size: number,
): MediaMetadata {
	return {
		kind: 'File',
		name,
		mime_type: mimeType,
		size,
		hash: hashOf(['File', name, mimeType, size]),
	};
}

export function voiceNote(durationMs: number): MediaMetadata {
	return {
		kind: 'VoiceNote',
		mime_type: 'audio/ogg',
		size: 12_000,
		duration_ms: durationMs,
		waveform: new Uint8Array(48).fill(90),
		hash: hashOf(['VoiceNote', durationMs]),
	};
}
