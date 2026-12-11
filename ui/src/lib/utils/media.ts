import { m } from '$lib/paraglide/messages.js';
import { compressImage } from '$lib/utils/compress';
import { isIos, isMobile, isTauriEnv } from '$lib/utils/environment';
import {
	openFileInput,
	pickFiles,
	pickNativeFiles,
	saveFile,
} from '$lib/utils/files';
import { saveAndOpenFile, savePhotoToGallery } from '$lib/utils/gallery';
import { convertFileSrc } from '@tauri-apps/api/core';
import { downloadDir } from '@tauri-apps/api/path';
import type {
	FileAttachment,
	Hash,
	OutgoingFile,
	OutgoingMedia,
	OutgoingPhoto,
	PhotoAttachment,
} from 'dash-chat-stores';

import limits from './media-limits.json';

/**
 * Draft voice note held in the composer before sending.
 */
export interface DraftVoiceNote {
	bytes: Uint8Array;
	mimeType: string;
	durationMs: number;
	waveform: Uint8Array;
}

export const MAX_STAGED_PHOTOS = 32;

// The backend rejects any single blob whose ciphertext (plaintext + AEAD tag)
// exceeds max_blob_bytes, so the composer cap leaves tag room for every
// possible attachment. media-limits.json mirrors the Rust constants and a
// test in dashchat-utils fails if either side drifts.
export const MAX_MESSAGE_BYTES =
	limits.max_blob_bytes - MAX_STAGED_PHOTOS * limits.blob_encryption_overhead;

export class AttachmentTooLargeError extends Error {
	readonly totalBytes: number;
	readonly maxBytes: number;
	constructor(totalBytes: number, maxBytes: number = MAX_MESSAGE_BYTES) {
		super(`Attachments total ${totalBytes} bytes, exceeds ${maxBytes}`);
		this.name = 'AttachmentTooLargeError';
		this.totalBytes = totalBytes;
		this.maxBytes = maxBytes;
	}
}

// No file name in the message: it would reach an error report unredacted.
export class UndecodablePhotoError extends Error {
	constructor() {
		super('could not decode photo');
		this.name = 'UndecodablePhotoError';
	}
}

export class UnreadableFileError extends Error {
	constructor() {
		super('could not read file');
		this.name = 'UnreadableFileError';
	}
}

/**
 * Draft media held in the composer before sending. Photos are staged already
 * compressed and measured, so one that can't be decoded is never in a draft.
 * Previews derive their object URL via the `objectUrl` action on the
 * `<img>`, so the draft carries no URLs that need revoking.
 */
export type DraftMedia =
	| { kind: 'photos'; items: OutgoingPhoto[] }
	| { kind: 'file'; file: File }
	| { kind: 'voice_note'; voice: DraftVoiceNote };

export type StagingError =
	| 'tooMany'
	| 'filesWithPhotos'
	| 'oneFileAtATime'
	| 'unreadableFile';

/** What a batch of picked files may add to a draft. */
export interface StagingPlan {
	photos: File[];
	file?: File;
	error?: StagingError;
}

// Only raster types that decode in every supported webview may enter the
// photo path; anything else (videos until <video> rendering exists, and
// formats with patchy decoder support like HEIC/AVIF/TIFF) stages and
// sends as a file attachment instead of producing a broken <img> on the
// recipient. The contact form reuses the set for what Sentry can preview.
const PHOTO_TYPES = new Set([
	'image/jpeg',
	'image/png',
	'image/webp',
	'image/gif',
]);

/** `accept` value for photo pickers, kept in sync with the photo path so a
 * "Photos" pick can't surface file-attachment error toasts. */
export const PHOTO_ACCEPT = [...PHOTO_TYPES].join(',');

/**
 * Pick media for the composer. On iOS the native picker opens the photo library
 * (PHPickerViewController) or the document browser directly; a web `<input
 * type=file>` would instead show a Photo Library / Take Photo / Choose File
 * action sheet. Everywhere else the web input already opens the right picker, so
 * it keeps using it. Resolves with at most `limit` of the chosen files, or
 * `null` if dismissed.
 */
export async function pickMedia(
	mode: 'image' | 'document',
	multiple: boolean,
	limit = Infinity,
): Promise<File[] | null> {
	if (isIos && isTauriEnv()) {
		return pickNativeFiles({ mode, multiple, limit });
	}
	const accept = mode === 'image' ? PHOTO_ACCEPT : undefined;
	const list = await pickFiles({ accept, multiple });
	return list ? Array.from(list).slice(0, limit) : null;
}

/**
 * Take a photo with the device camera, resolving with it or `null` if the user
 * backed out. `'user'` asks for the camera facing the user, which only iOS
 * honors.
 */
export async function capturePhoto(
	camera: '' | 'user' = '',
): Promise<File | null> {
	const list = await openFileInput({ accept: 'image/*', capture: camera });
	return list?.[0] ?? null;
}

export function isVisualFile(file: File): boolean {
	return PHOTO_TYPES.has(file.type);
}

/**
 * Decide what `files` may add to the current draft following Signal's mixing
 * rules: photos append (up to `MAX_STAGED_PHOTOS`, accepting a partial
 * batch), a non-image file can only be staged alone, and nothing can be added
 * once a file is staged. On a rule violation nothing is added.
 */
export function planStaging(
	current: DraftMedia | undefined,
	files: File[],
): StagingPlan {
	if (files.length === 0) return { photos: [] };
	if (current?.kind === 'file') {
		return { photos: [], error: 'oneFileAtATime' };
	}
	const visual = files.filter(isVisualFile);
	const nonVisual = files.filter(f => !isVisualFile(f));
	if (nonVisual.length > 0) {
		if (current || visual.length > 0) {
			return { photos: [], error: 'filesWithPhotos' };
		}
		if (nonVisual.length > 1) {
			return { photos: [], error: 'oneFileAtATime' };
		}
		return { photos: [], file: nonVisual[0] };
	}
	const staged = current?.kind === 'photos' ? current.items.length : 0;
	const room = MAX_STAGED_PHOTOS - staged;
	if (room <= 0) return { photos: [], error: 'tooMany' };
	return {
		photos: visual.slice(0, room),
		error: visual.length > room ? 'tooMany' : undefined,
	};
}

/**
 * Convert composer-side draft to the wire-format `Media` for sending,
 * enforcing a total-size cap; throws `AttachmentTooLargeError` if the payload
 * exceeds it.
 */
export async function draftToMedia(draft: DraftMedia): Promise<OutgoingMedia> {
	if (draft.kind === 'file' && draft.file.size > MAX_MESSAGE_BYTES) {
		throw new AttachmentTooLargeError(draft.file.size);
	}
	const media = await buildMedia(draft);
	const total = totalMediaBytes(media);
	if (total > MAX_MESSAGE_BYTES) {
		throw new AttachmentTooLargeError(total);
	}
	return media;
}

/** Compress and measure a picked photo. Rejects with `UnreadableFileError`
 * when it can't be read and `UndecodablePhotoError` when it can't be decoded. */
export async function prepareOutgoingPhoto(file: File): Promise<OutgoingPhoto> {
	const compressed = await compressImage(await inMemoryCopy(file));
	const { width, height } = await imageDimensions(compressed);
	return {
		data: new Uint8Array(await compressed.arrayBuffer()),
		name: compressed.name,
		mime_type: compressed.type || 'application/octet-stream',
		width,
		height,
	};
}

/** Rejects with `UnreadableFileError` when `file` can't be read. */
// A picked file is a reference its provider can withdraw between reads (seen
// on Android), so it is read once and used from that copy.
export async function inMemoryCopy(file: File): Promise<File> {
	try {
		return new File([await file.arrayBuffer()], file.name, {
			type: file.type,
		});
	} catch (e) {
		if (e instanceof DOMException) throw new UnreadableFileError();
		throw e;
	}
}

async function buildMedia(draft: DraftMedia): Promise<OutgoingMedia> {
	if (draft.kind === 'photos') {
		return { kind: 'photos', photos: draft.items };
	}
	if (draft.kind === 'voice_note') {
		return {
			kind: 'voice_note',
			voice_note: {
				data: draft.voice.bytes,
				mime_type: draft.voice.mimeType,
				duration_ms: draft.voice.durationMs,
				waveform: draft.voice.waveform,
			},
		};
	}
	const file: OutgoingFile = {
		data: new Uint8Array(await draft.file.arrayBuffer()),
		name: draft.file.name,
		mime_type: draft.file.type || 'application/octet-stream',
	};
	return { kind: 'file', file };
}

async function imageDimensions(
	file: File,
): Promise<{ width: number; height: number }> {
	try {
		const bitmap = await createImageBitmap(file);
		const dimensions = { width: bitmap.width, height: bitmap.height };
		bitmap.close();
		return dimensions;
	} catch {
		// The Android webview's createImageBitmap rejects encodings the <img>
		// decoder reads fine — greyscale+alpha PNGs, for one. An image neither
		// can decode is one the recipient could not render either, so let that
		// throw rather than send a photo with no measurable size.
		return await imgDimensions(file);
	}
}

function imgDimensions(file: File): Promise<{ width: number; height: number }> {
	const url = URL.createObjectURL(file);
	return new Promise((resolve, reject) => {
		const img = new Image();
		img.onload = () => {
			URL.revokeObjectURL(url);
			resolve({ width: img.naturalWidth, height: img.naturalHeight });
		};
		img.onerror = () => {
			URL.revokeObjectURL(url);
			reject(new UndecodablePhotoError());
		};
		img.src = url;
	});
}

function totalMediaBytes(media: OutgoingMedia): number {
	if (media.kind === 'photos') {
		return media.photos.reduce((sum, p) => sum + p.data.byteLength, 0);
	}
	if (media.kind === 'voice_note') {
		return media.voice_note.data.byteLength;
	}
	return media.file.data.byteLength;
}

/**
 * Display box for a lone photo in the message timeline, from its
 * sender-measured pixel dimensions: natural width clamped to 200–300px,
 * height derived from the aspect ratio and clamped to 50–450px (the image
 * covers the box, cropping when the height clamp bites). Mirrors
 * Signal-Desktop's `getImageDimensionsForTimeline`.
 */
export function timelineImageBox(photo: PhotoAttachment): {
	width: number;
	height: number;
} {
	if (photo.width <= 0 || photo.height <= 0) return { width: 200, height: 50 };
	const width = Math.max(Math.min(300, photo.width), 200);
	const height = Math.max(
		Math.min(450, Math.round((width * photo.height) / photo.width)),
		50,
	);
	return { width, height };
}

/** Uppercase extension for a filename, max 4 chars; '' when there is none. */
export function fileExtension(name: string): string {
	const dot = name.lastIndexOf('.');
	if (dot <= 0 || dot === name.length - 1) return '';
	return name
		.slice(dot + 1)
		.toUpperCase()
		.slice(0, 4);
}

export function formatFileSize(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
	if (bytes < 1024 * 1024 * 1024)
		return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
	return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/**
 * Save a photo: straight to the device gallery on mobile (Pictures via
 * MediaStore on Android, the photo library on iOS), a native save dialog on
 * desktop Tauri, or an anchor-download in the browser. Returns `true` when it
 * was saved (so the caller can confirm with a toast) and `false` when the user
 * cancelled the desktop dialog. Throws on unexpected failure.
 */
export async function savePhoto(photo: PhotoAttachment): Promise<boolean> {
	if (isTauriEnv() && isMobile) {
		await savePhotoToGallery(photo);
		return true;
	}
	return saveToDisk(photo);
}

/**
 * Save a file attachment: saved to the app storage and opened with the system
 * handler on mobile, a native save dialog on desktop Tauri, or an
 * anchor-download in the browser. Returns `true` only when written via the
 * desktop dialog (so the caller can confirm with a toast). Throws on
 * unexpected failure.
 */
export async function saveFileAttachment(
	file: FileAttachment,
): Promise<boolean> {
	if (isTauriEnv() && isMobile) {
		await saveAndOpenFile(file);
		return false;
	}
	return saveToDisk(file);
}

async function saveToDisk(
	file: FileAttachment | PhotoAttachment,
): Promise<boolean> {
	const data = await loadMediaBytes(file);
	return saveFile(
		data,
		await downloadDir().catch(() => ''),
		file.name,
		file.mime_type,
		m.saveFile(),
	);
}

/** Webview URL that the `irohblob://` URI scheme handler serves the blob's
 * bytes from. The handler reads the blob from the node's local store. */
export function blobUrl(hash: Hash): string {
	return convertFileSrc(hash, 'irohblob');
}

/** Like `blobUrl`, but asks the handler to decode the Ogg/Opus voice note to
 * WAV so a webview `<audio>` element can play it natively. */
export function voiceAudioUrl(hash: Hash): string {
	return `${blobUrl(hash)}?decode=wav`;
}

/**
 * Source URL for rendering a media item: the `irohblob://` URL its bytes are
 * served from. The handler reads the blob from the node's local store; the
 * webview caches the response (hashes are content-addressed, so immutable).
 */
export function mediaSrc(item: PhotoAttachment | FileAttachment): string {
	return blobUrl(item.hash);
}

/** Display size of a media item, from its stored metadata. */
export function mediaSize(item: PhotoAttachment | FileAttachment): number {
	return item.size;
}

/** Thrown when a media item's blob bytes can't be fetched — typically because
 * the blob hasn't synced to this device yet. Expected, so callers should not
 * surface it as an unexpected error. */
export class BlobLoadError extends Error {
	constructor(hash: Hash) {
		super(`failed to load blob ${hash}`);
		this.name = 'BlobLoadError';
	}
}

/** Raw bytes of a media item, fetched from the `irohblob://` scheme. */
export async function loadMediaBytes(
	item: PhotoAttachment | FileAttachment,
): Promise<Uint8Array> {
	const res = await fetch(blobUrl(item.hash));
	if (!res.ok) throw new BlobLoadError(item.hash);
	return new Uint8Array(await res.arrayBuffer());
}
