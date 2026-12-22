import type { Hash } from './ids';

/**
 * A renderable photo attachment. Carries only the blob `hash` and metadata —
 * never the raw bytes. The bytes live in the iroh-blobs store and are loaded
 * lazily via the `irohblob://` URI scheme (see `mediaSrc` / `loadMediaBytes`).
 */
export interface PhotoAttachment {
	/** Blob hash of the stored bytes. */
	hash: Hash;
	/** Encoded size in bytes, from the stored metadata. */
	size: number;
	name: string;
	mime_type: string;
	/** Pixel dimensions measured by the sender, for sizing the placeholder
	 * before the blob loads. */
	width: number;
	height: number;
}

/** A renderable non-image file attachment. See `Photo` — hash + metadata only. */
export interface FileAttachment {
	hash: Hash;
	size: number;
	name: string;
	mime_type: string;
}

export interface VoiceNote {
	hash: Hash;
	mime_type: string;
	duration_ms: number;
	waveform: Uint8Array;
}

/**
 * Renderable media attached to a chat message. A message has either a set of
 * photos, a single file, or a single voice note. Built from a log's
 * `MediaBundle` via `mediaBundleToAttachment`; carries hashes, not bytes.
 */
export type MediaAttachment =
	| { kind: 'photos'; photos: PhotoAttachment[] }
	| { kind: 'file'; file: FileAttachment }
	| { kind: 'voice_note'; voice_note: VoiceNote };

/**
 * Raw bytes leaving the composer for the backend to store. `data` carries raw
 * bytes — NOT base64; in-process it is a `Uint8Array`, and over Tauri JSON IPC
 * a `Vec<u8>` arrives as `number[]`. This is the *only* media shape that holds
 * bytes: once `store_media` has stored them, all reads go through `irohblob://`.
 * Mirrors `dashchat_node::OutgoingMedia`.
 */
export type OutgoingMedia =
	| { kind: 'photos'; photos: OutgoingPhoto[] }
	| { kind: 'file'; file: OutgoingFile }
	| { kind: 'voice_note'; voice_note: OutgoingVoiceNote };

export interface OutgoingPhoto {
	data: Uint8Array;
	name: string;
	mime_type: string;
	width: number;
	height: number;
}

export interface OutgoingFile {
	data: Uint8Array;
	name: string;
	mime_type: string;
}

export interface OutgoingVoiceNote {
	data: Uint8Array;
	mime_type: string;
	duration_ms: number;
	waveform: Uint8Array;
}

/**
 * Metadata for a single stored blob. A message log carries these in place of
 * the raw bytes; the bytes live in the iroh-blobs store and are fetched lazily
 * via the `irohblob://` URI scheme. Mirrors the `#[serde(tag = "kind")]` enum
 * `dashchat_node::MediaMetadata`: each variant carries only what its kind needs.
 */
export type MediaMetadata =
	| {
			kind: 'Photo';
			name: string;
			mime_type: string;
			size: number;
			width: number;
			height: number;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  }
	| {
			kind: 'File';
			name: string;
			mime_type: string;
			size: number;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  }
	| {
			kind: 'VoiceNote';
			mime_type: string;
			size: number;
			duration_ms: number;
			waveform: Uint8Array;
			hash: Hash;
			group_secret_id: string;
			nonce: string;
	  };

/** Matches `dashchat_node::MediaBundle`, which serializes as a flat array. */
export type MediaBundle = MediaMetadata[];

/**
 * Convert the blob metadata stored in a message log into the renderable
 * `MediaAttachment` shape. Mirrors `Node::load_media`: a lone file becomes a `file`
 * attachment, otherwise the items become `photos`. The resulting photos/file
 * carry only a `hash` (no bytes).
 */
export function mediaBundleToAttachment(
	meta: MediaBundle | null | undefined,
): MediaAttachment | null {
	if (!meta || meta.length === 0) return null;
	const file = meta.find(item => item.kind === 'File');
	if (file) {
		return {
			kind: 'file',
			file: {
				name: file.name,
				mime_type: file.mime_type,
				size: file.size,
				hash: file.hash,
			},
		};
	}
	const voiceNote = meta.find(item => item.kind === 'VoiceNote');
	if (voiceNote) {
		return {
			kind: 'voice_note',
			voice_note: {
				mime_type: voiceNote.mime_type,
				duration_ms: voiceNote.duration_ms,
				waveform: voiceNote.waveform,
				hash: voiceNote.hash,
			},
		};
	}
	const photos: PhotoAttachment[] = meta
		.filter(item => item.kind === 'Photo')
		.map(item => ({
			name: item.name,
			mime_type: item.mime_type,
			size: item.size,
			width: item.width,
			height: item.height,
			hash: item.hash,
		}));
	return photos.length > 0 ? { kind: 'photos', photos } : null;
}
