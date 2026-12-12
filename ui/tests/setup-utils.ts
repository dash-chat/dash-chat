/**
 * Registers browser-side test utilities on `window.__test`.
 *
 * Only keep helpers here that genuinely need to execute inside the page:
 *   - app-bound helpers (`tr`/`goto`/`setLocale`)
 *   - browser-event helpers (`simulateUpdate`, `hasText`)
 *
 * Single-purpose DOM queries belong in `e2e-tests/helpers/pages/*`.
 */
import { appCacheDir, join } from '@tauri-apps/api/path';
import { mkdir, writeFile } from '@tauri-apps/plugin-fs';
import { invokeAfterSetup } from 'dash-chat-stores';
import * as wifi from 'tauri-plugin-wifi-api';

import {
	CONNECTION_STATUS_TAGS,
	type ConnectionStatusTag,
} from '../src/lib/components/connection/connection-status-tags';
import type { m } from '../src/lib/paraglide/messages.js';
import { isMobile } from '../src/lib/utils/environment';
import { discardPendingCrashReport } from '../src/lib/utils/error-report';

const requestJoinOutcomes = new Map<string, string>();

type Messages = typeof m;

/** Fake recent-photos data the composer strip reads via `window.__test`. This is
 * the single source of truth for the seam's shape — `$lib/utils/recent-photos`
 * infers it from the `window.__test` declaration below. Kept here (not imported
 * from the `$lib`-aliased prod module) so the e2e tsconfig, which compiles this
 * file for the global augmentation, doesn't have to resolve `$lib`. */
export interface RecentPhotosTestData {
	permission: 'granted' | 'denied' | 'prompt';
	photos: { id: string; name: string; mimeType: string; dataUrl: string }[];
}
type MessageKey = Extract<keyof Messages, string>;
type MessageParams<K extends MessageKey> = Parameters<Messages[K]>[0];

/** Trigger UpdaterBanner into a specific state via custom event. */
function simulateUpdate(
	state:
		| 'available'
		| 'misplaced'
		| 'moving'
		| 'moveError'
		| 'downloading'
		| 'ready'
		| 'error'
		| 'hidden',
) {
	window.dispatchEvent(
		new CustomEvent('test-simulate-update', { detail: state }),
	);
}

/** Force any BlobImage whose alt matches into its error/retry state. */
function forceBlobError(alt: string) {
	window.dispatchEvent(
		new CustomEvent('test-blob-force-error', { detail: alt }),
	);
}

/** Resolves once the page has painted its current layout and delivered that
 * paint's IntersectionObserver callbacks. */
function nextPaint(): Promise<void> {
	return new Promise(resolve =>
		requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
	);
}

/** True if the first element matching `selector` contains `text`. */
function hasText(selector: string, text: string): boolean {
	return document.querySelector(selector)?.textContent?.includes(text) ?? false;
}

export interface ConnectionStatusSample {
	/** Null while the chip is not mounted. */
	status: ConnectionStatusTag | null;
	/** Epoch ms on the device, so samples can be ordered against each other
	 * without comparing against the test runner's clock on another machine. */
	at: number;
	/** Whether the page was on screen when this was rendered. A status the app
	 * painted while hidden was never shown to anyone; only what survives to the
	 * next `visible` moment is a bug the user can see. */
	visibility: DocumentVisibilityState;
	/** True for the sample taken at a visibility transition rather than at a
	 * DOM mutation — what was on screen at the instant the page became visible,
	 * which no mutation reports because nothing changed. */
	onVisibilityChange: boolean;
}

const connectionStatuses: ConnectionStatusSample[] = [];
let connectionStatusObserver: MutationObserver | undefined;
let connectionStatusToken: string | undefined;

function isConnectionStatusTag(
	status: string | undefined,
): status is ConnectionStatusTag {
	return (CONNECTION_STATUS_TAGS as readonly (string | undefined)[]).includes(
		status,
	);
}

/** The status the connection chip renders, or null while it is not mounted. */
function connectionStatus(): ConnectionStatusTag | null {
	const chip = document.querySelector<HTMLElement>(
		'[data-testid="connection-status"]',
	);
	if (!chip) return null;
	const status = chip.dataset.status;
	if (!isConnectionStatusTag(status))
		throw new Error(`connectionStatus: unexpected data-status="${status}"`);
	return status;
}

/** Start recording every connection status the indicator renders, returning a
 * token identifying this recording. A MutationObserver rather than polling: its
 * callback runs as a microtask on the mutation itself, so a status held for a
 * single frame is still recorded. That is the case worth catching — a stale
 * "disconnected" painted on resume and replaced milliseconds later by the
 * backend's re-measurement is invisible to any sampler, but the user sees it. */
function sampleConnectionStatus(onVisibilityChange: boolean) {
	const status = connectionStatus();
	const previous = connectionStatuses[connectionStatuses.length - 1];
	// A visibility transition is always recorded: what was on screen the moment
	// the page came back is the whole question, and it produces no mutation
	// because the DOM did not change.
	if (!onVisibilityChange && previous?.status === status) return;
	connectionStatuses.push({
		status,
		at: Date.now(),
		visibility: document.visibilityState,
		onVisibilityChange,
	});
}

function recordConnectionStatus(): string {
	connectionStatuses.length = 0;
	connectionStatusToken = `${Date.now()}-${Math.random()}`;
	sampleConnectionStatus(false);
	if (connectionStatusObserver === undefined) {
		connectionStatusObserver = new MutationObserver(() =>
			sampleConnectionStatus(false),
		);
		connectionStatusObserver.observe(document.body, {
			subtree: true,
			childList: true,
			attributes: true,
			attributeFilter: ['data-status'],
		});
		document.addEventListener('visibilitychange', () =>
			sampleConnectionStatus(true),
		);
	}
	return connectionStatusToken;
}

/** The distinct connection statuses rendered since [`recordConnectionStatus`],
 * in order, with the token of the recording they came from. A caller that gets
 * back a different token than it started is looking at a fresh page — the
 * webview reloaded and the history it wanted was lost, which must not read as
 * "nothing was ever shown". */
function connectionStatusHistory(): {
	token: string | null;
	statuses: ConnectionStatusSample[];
} {
	return {
		token: connectionStatusToken ?? null,
		statuses: [...connectionStatuses],
	};
}

export interface PhotoVisibilitySample {
	shown: boolean;
	at: number;
}

let photoVisibilityLabel: string | undefined;
let photoVisibilityToken: string | undefined;
const photoVisibility: PhotoVisibilitySample[] = [];
let photoVisibilityObserver: MutationObserver | undefined;

/** Whether a decoded photo whose alt contains `label` is on screen: an `<img>`
 * that finished loading, not its spinner or its reload placeholder. */
function photoShown(label: string): boolean {
	return Array.from(
		document.querySelectorAll<HTMLImageElement>('[data-testid="blob-image"]'),
	).some(
		img =>
			img.alt.includes(label) &&
			img.complete &&
			img.naturalWidth > 0 &&
			img.parentElement?.querySelector('[data-testid="blob-image-loading"]') ===
				null,
	);
}

function samplePhotoVisibility() {
	if (photoVisibilityLabel === undefined) return;
	const shown = photoShown(photoVisibilityLabel);
	if (photoVisibility[photoVisibility.length - 1]?.shown === shown) return;
	photoVisibility.push({ shown, at: Date.now() });
}

/** Start recording every change in whether the photo whose alt contains
 * `label` is on screen. Mutations catch a swap that lasts a single frame; the
 * poll catches an `<img>` finishing its decode, which mutates nothing. */
function recordPhotoVisibility(label: string): string {
	photoVisibilityLabel = label;
	photoVisibility.length = 0;
	photoVisibilityToken = `${Date.now()}-${Math.random()}`;
	samplePhotoVisibility();
	if (photoVisibilityObserver === undefined) {
		photoVisibilityObserver = new MutationObserver(samplePhotoVisibility);
		photoVisibilityObserver.observe(document.body, {
			subtree: true,
			childList: true,
			attributes: true,
			attributeFilter: ['src'],
		});
		setInterval(samplePhotoVisibility, 25);
	}
	return photoVisibilityToken;
}

/** The shown/hidden transitions of the photo since [`recordPhotoVisibility`],
 * with the token of the recording they came from, so a caller can tell a
 * reloaded page from a photo that never changed. */
function photoVisibilityHistory(): {
	token: string | null;
	samples: PhotoVisibilitySample[];
} {
	return {
		token: photoVisibilityToken ?? null,
		samples: [...photoVisibility],
	};
}

const messageStatuses: Array<string | null> = [];
let messageStatusObserver: MutationObserver | undefined;

/** The `data-status` of the status indicator inside the message whose text
 * contains `text`, or null when it shows none. */
function messageStatus(text: string): string | null {
	const wrapper = Array.from(
		document.querySelectorAll<HTMLElement>('[data-message-hash]'),
	).find(el => el.textContent?.includes(text));
	return (
		wrapper?.querySelector<HTMLElement>('[data-testid="message-status"]')
			?.dataset.status ?? null
	);
}

/** Start recording every status the message whose text contains `text`
 * shows, catching one that lasts a single frame. */
function recordMessageStatuses(text: string) {
	messageStatusObserver?.disconnect();
	messageStatuses.length = 0;
	const sample = () => {
		const status = messageStatus(text);
		if (messageStatuses[messageStatuses.length - 1] !== status) {
			messageStatuses.push(status);
		}
	};
	sample();
	messageStatusObserver = new MutationObserver(sample);
	messageStatusObserver.observe(document.body, {
		subtree: true,
		childList: true,
		characterData: true,
		attributes: true,
		attributeFilter: ['data-status'],
	});
}

function recordedMessageStatuses(): Array<string | null> {
	return [...messageStatuses];
}

const mediaDownloads = new Map<string, number>();
let mediaObserver: PerformanceObserver | undefined;

/** Start recording how long each blob request takes. An observer rather than a
 * read of `performance.getEntriesByType` at the end: the resource-timing buffer
 * holds a few hundred entries and a media-heavy chat overruns it. */
function recordMediaDownloads() {
	if (mediaObserver !== undefined) return;
	mediaObserver = new PerformanceObserver(list => {
		for (const entry of list.getEntries()) {
			// First request only: a blob rendered on a second surface (gallery cell,
			// filmstrip thumb, lightbox stage) re-requests the same URL and is served
			// from cache, which would otherwise overwrite the real download with ~0.
			if (!mediaDownloads.has(entry.name)) {
				mediaDownloads.set(entry.name, entry.duration);
			}
		}
	});
	mediaObserver.observe({ type: 'resource', buffered: true });
	recordBlobImageLoads();
}

/** WebKit keeps no resource timing for a custom scheme, so where blobs are served
 * from `irohblob://` a photo's download is timed from its `<img>` appearing to its
 * `load` event. */
function recordBlobImageLoads() {
	const appearedAt = new Map<string, number>();
	const noteAppeared = (img: HTMLImageElement) => {
		if (img.src.startsWith('irohblob:') && !appearedAt.has(img.src)) {
			appearedAt.set(img.src, performance.now());
		}
	};
	new MutationObserver(records => {
		for (const record of records) {
			if (record.target instanceof HTMLImageElement) {
				noteAppeared(record.target);
			}
			for (const node of record.addedNodes) {
				if (!(node instanceof Element)) continue;
				if (node instanceof HTMLImageElement) noteAppeared(node);
				node.querySelectorAll('img').forEach(noteAppeared);
			}
		}
	}).observe(document.documentElement, {
		childList: true,
		subtree: true,
		attributes: true,
		attributeFilter: ['src'],
	});
	document.addEventListener(
		'load',
		e => {
			if (!(e.target instanceof HTMLImageElement)) return;
			const appeared = appearedAt.get(e.target.src);
			if (appeared !== undefined && !mediaDownloads.has(e.target.src)) {
				mediaDownloads.set(e.target.src, performance.now() - appeared);
			}
		},
		true,
	);
}

/** Milliseconds the photo whose alt contains `label` spent downloading — the
 * webview issuing the `irohblob://` request to its last byte — or null while it
 * is still in flight. Needs `recordMediaDownloads` to have run first. */
function photoDownloadMs(label: string): number | null {
	const img = Array.from(document.querySelectorAll('img')).find(i =>
		i.alt.includes(label),
	);
	if (img === undefined) return null;
	const ms = mediaDownloads.get(img.src);
	return ms === undefined ? null : Math.round(ms);
}

/** Turn the persisted p2p setting off and rebuild this agent's node without
 * peer-to-peer connectivity, so it syncs through mailboxes only. Resolves once
 * the rebuilt node is live. */
function disableP2p(): Promise<void> {
	return invokeAfterSetup('set_p2p_enabled', { enabled: false });
}

/** Take every notification this app has posted off the device. */
function clearNotifications(): Promise<void> {
	return invokeAfterSetup('plugin:notification|remove_active');
}

/** Reset the app to first-launch state: clear web storage, the app's
 * notifications, which the OS would otherwise keep, and any held crash report,
 * which lives outside the data dir and would cover every later spec's first
 * screen with its sheet, then run the real
 * `delete_account` command — the same code path as Settings → Account →
 * Delete account — which shuts the node down, deletes the data dir, and (on
 * mobile) exits the app. The iOS e2e harness calls this before each spec
 * instead of reinstalling the .ipa, which is the only other way iOS can reset
 * app data. Fire-and-forget: on mobile the command exits the app, so its
 * invoke never resolves. */
function resetToFirstLaunch(): void {
	localStorage.clear();
	sessionStorage.clear();
	void Promise.allSettled([
		clearNotifications(),
		discardPendingCrashReport(),
	]).finally(() => invokeAfterSetup('delete_account'));
}

/** Summon the Android soft keyboard for the currently focused input. A
 * WebDriver click focuses the input but does not reliably raise the IME, so
 * keyboard-behavior specs summon it natively, the way the app itself does. */
function showKeyboard(): Promise<void> {
	return invokeAfterSetup('plugin:virtual-keyboard|show');
}
export interface TestFileSpec {
	name: string;
	mimeType: string;
	/** Raw bytes. Omit and pass `size` for a large zero-filled file so a huge
	 * array doesn't have to cross the WebDriver bridge. */
	bytes?: number[];
	size?: number;
}

/** xorshift32 over `buf`. Deterministic per seed, and incompressible enough
 * that a measured payload size is the size that actually crosses the wire. */
function fillPseudoRandom(buf: Uint8Array | Uint8ClampedArray, seed: number) {
	let x = seed >>> 0 || 1;
	for (let i = 0; i < buf.length; i++) {
		x ^= x << 13;
		x >>>= 0;
		x ^= x >>> 17;
		x ^= x << 5;
		x >>>= 0;
		buf[i] = x & 0xff;
	}
}

function specsToDataTransfer(specs: TestFileSpec[]): DataTransfer {
	const dt = new DataTransfer();
	for (const spec of specs) {
		const data = spec.bytes
			? new Uint8Array(spec.bytes)
			: new Uint8Array(spec.size ?? 0);
		dt.items.add(new File([data], spec.name, { type: spec.mimeType }));
	}
	return dt;
}

function specsToFiles(specs: TestFileSpec[]): File[] {
	return specs.map(spec => {
		const data = spec.bytes
			? new Uint8Array(spec.bytes)
			: new Uint8Array(spec.size ?? 0);
		return new File([data], spec.name, { type: spec.mimeType });
	});
}

function dispatchPaste(files: File[]) {
	const textarea = document.querySelector(
		'[data-testid="message-input-textarea"]',
	);
	if (!textarea) throw new Error('Composer textarea not found');
	const event = new ClipboardEvent('paste', {
		bubbles: true,
		cancelable: true,
	});
	// A synthetic DataTransfer reports an empty `.files` in WKWebView (iOS), so the
	// composer's paste handler (which reads `clipboardData.files`) sees nothing.
	// Expose a plain FileList-like that every engine reads correctly.
	Object.defineProperty(event, 'clipboardData', { value: { files } });
	textarea.dispatchEvent(event);
}

export interface NoisePhotoSpec {
	name: string;
	width: number;
	height: number;
	quality?: number;
}

/**
 * Paste a synthesized noise JPEG of the given pixel size, resolving with the
 * bytes it encoded to. Noise rather than flat colour so JPEG can't compress the
 * payload away and every call yields a distinct blob — a repeated identical
 * photo would resolve from the receiver's blob store and measure nothing.
 */
async function pasteNoisePhoto(spec: NoisePhotoSpec): Promise<number> {
	// Seeded by name as well as the clock: on the clock alone, two attaches
	// landing in the same millisecond encode to identical bytes and collapse into
	// one blob.
	let seed = Date.now() & 0xffffffff;
	for (let i = 0; i < spec.name.length; i++) {
		seed = (seed * 31 + spec.name.charCodeAt(i)) | 0;
	}
	const blob = await noiseJpeg(
		spec.width,
		spec.height,
		seed,
		spec.quality ?? 0.9,
	);
	dispatchPaste([new File([blob], spec.name, { type: 'image/jpeg' })]);
	return blob.size;
}

function noiseJpeg(
	width: number,
	height: number,
	seed: number,
	quality: number,
): Promise<Blob> {
	const canvas = document.createElement('canvas');
	canvas.width = width;
	canvas.height = height;
	const ctx = canvas.getContext('2d');
	if (!ctx) throw new Error('canvas context failed');
	const image = ctx.createImageData(width, height);
	fillPseudoRandom(image.data, seed);
	for (let i = 3; i < image.data.length; i += 4) image.data[i] = 255;
	ctx.putImageData(image, 0, 0);
	return new Promise<Blob>((resolve, reject) =>
		canvas.toBlob(
			b => (b ? resolve(b) : reject(new Error('canvas.toBlob failed'))),
			'image/jpeg',
			quality,
		),
	);
}

/** `file` as it is once its provider withdraws it: its bytes can no longer
 * be read. */
function withdrawn(file: File): File {
	file.arrayBuffer = () =>
		Promise.reject(
			new DOMException(
				'The requested file could not be read',
				'NotReadableError',
			),
		);
	return file;
}

function pasteUnreadableFile(name: string) {
	dispatchPaste([
		withdrawn(new File(['unreadable'], name, { type: 'text/plain' })),
	]);
}

/** Paste a photo that decodes but whose bytes can no longer be read. */
async function pasteUnreadablePhoto(name: string): Promise<void> {
	const blob = await noiseJpeg(64, 64, 1, 0.9);
	const file = withdrawn(new File([blob], name, { type: 'image/jpeg' }));
	dispatchPaste([file]);
}

/**
 * Dispatch a synthetic paste of the given files onto the composer textarea.
 * WebKit drops constructor-init clipboardData, so it is attached via
 * defineProperty.
 */
function pasteFiles(specs: TestFileSpec[]) {
	dispatchPaste(specsToFiles(specs));
}

/**
 * Dispatch a synthetic drop of the given files on the window, exercising the
 * MediaDropOverlay HTML5 pipeline. See `pasteFiles` for the defineProperty
 * rationale.
 */
/** Hand the file input with `testId` these files, the way picking them
 * would. */
function pickFilesInto(testId: string, specs: TestFileSpec[]) {
	const input = document.querySelector<HTMLInputElement>(
		`[data-testid="${testId}"]`,
	);
	if (!input) throw new Error(`No file input with the test id ${testId}`);
	input.files = specsToDataTransfer(specs).files;
	input.dispatchEvent(new Event('change', { bubbles: true }));
}

function dispatchDrag(type: 'dragenter' | 'drop', specs: TestFileSpec[]) {
	const event = new DragEvent(type, { bubbles: true, cancelable: true });
	Object.defineProperty(event, 'dataTransfer', {
		value: specsToDataTransfer(specs),
	});
	window.dispatchEvent(event);
}

/** Drag files over the window without letting go of them. */
function dragFilesOver(specs: TestFileSpec[]) {
	dispatchDrag('dragenter', specs);
}

function dropFiles(specs: TestFileSpec[]) {
	dragFilesOver(specs);
	dispatchDrag('drop', specs);
}

function buildSilentWav(durationMs: number): Uint8Array {
	const sampleRate = 16000;
	const numSamples = Math.max(1, Math.floor((sampleRate * durationMs) / 1000));
	const dataSize = numSamples * 2;
	const buffer = new ArrayBuffer(44 + dataSize);
	const view = new DataView(buffer);
	const writeStr = (offset: number, s: string) => {
		for (let i = 0; i < s.length; i++)
			view.setUint8(offset + i, s.charCodeAt(i));
	};
	writeStr(0, 'RIFF');
	view.setUint32(4, 36 + dataSize, true);
	writeStr(8, 'WAVE');
	writeStr(12, 'fmt ');
	view.setUint32(16, 16, true);
	view.setUint16(20, 1, true); // PCM
	view.setUint16(22, 1, true); // mono
	view.setUint32(24, sampleRate, true);
	view.setUint32(28, sampleRate * 2, true); // byte rate
	view.setUint16(32, 2, true); // block align
	view.setUint16(34, 16, true); // bits per sample
	writeStr(36, 'data');
	view.setUint32(40, dataSize, true);
	return new Uint8Array(buffer);
}

/** Bypasses the native recorder (no microphone in the WebKitGTK harness); the
 * composer listens for `test-inject-voice-message`. */
function injectVoiceMessage(durationMs = 3000, audioDurationMs = durationMs) {
	const wav = buildSilentWav(audioDurationMs);
	const waveform = Array.from({ length: 48 }, (_, i) => 40 + (i % 5) * 40);
	window.dispatchEvent(
		new CustomEvent('test-inject-voice-message', {
			detail: { bytes: Array.from(wav), durationMs, waveform },
		}),
	);
}

/** Result of injecting a voice message through the real transcode command. */
export interface RecordedVoiceMessage {
	isOgg: boolean;
	opusBytes: number;
	wavBytes: number;
	durationMs: number;
}

/** Unlike `injectVoiceMessage`, this runs a synthesized WAV through the real
 * `transcode_voice_message` command, so the injected draft is genuine Ogg/Opus
 * with a Rust-derived duration and waveform — exercising the transcode pipeline
 * end to end. Returns facts the spec asserts on. */
async function injectRecordedVoiceMessage(
	durationMs = 1000,
): Promise<RecordedVoiceMessage> {
	const wav = buildSilentWav(durationMs);
	const cache = await appCacheDir();
	await mkdir(cache, { recursive: true });
	const path = await join(cache, `dc-voice-test-${crypto.randomUUID()}.wav`);
	await writeFile(path, wav);

	const res = await invokeAfterSetup<{
		opus: number[];
		durationMs: number;
		waveform: number[];
	}>('transcode_voice_message', { path });

	// "OggS" magic marks a valid Ogg stream.
	const isOgg =
		res.opus.length >= 4 &&
		res.opus[0] === 0x4f &&
		res.opus[1] === 0x67 &&
		res.opus[2] === 0x67 &&
		res.opus[3] === 0x53;

	window.dispatchEvent(
		new CustomEvent('test-inject-voice-message', {
			detail: {
				bytes: res.opus,
				durationMs: res.durationMs,
				waveform: res.waveform,
				mimeType: 'audio/ogg',
			},
		}),
	);
	return {
		isOgg,
		opusBytes: res.opus.length,
		wavBytes: wav.length,
		durationMs: res.durationMs,
	};
}

/** Seeks to `fraction` of the real audio length, so specs can assert the
 * scrubber follows the audio rather than the recorded metadata. */
function voiceSeekFraction(fraction: number): number {
	const audio = document.querySelector<HTMLAudioElement>(
		'[data-testid="message-attachment-voice"] audio',
	);
	if (!audio || !isFinite(audio.duration) || audio.duration <= 0) return -1;
	audio.pause();
	audio.currentTime = Math.max(0, Math.min(1, fraction)) * audio.duration;
	return audio.currentTime / audio.duration;
}

function voiceProgress(): number {
	const played = document.querySelector<HTMLElement>(
		'[data-testid="voice-scrubber-played"]',
	);
	if (!played) return 0;
	return parseFloat(played.style.width) / 100 || 0;
}

/** Fails the next voice-note byte fetch after `delayMs` so the spinner stays
 * observable. Only `irohblob` is intercepted, and `fetch` is restored at once. */
function failNextVoiceLoad(delayMs = 0) {
	const original = window.fetch;
	window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
		const url =
			typeof input === 'string'
				? input
				: input instanceof URL
					? input.href
					: input.url;
		if (!url.includes('irohblob')) return original(input, init);
		window.fetch = original;
		return new Promise<Response>((_, reject) =>
			setTimeout(
				() => reject(new Error('test: forced voice load failure')),
				delayMs,
			),
		);
	};
}

/** What a file input the app opened was configured to ask the OS for. */
export interface FilePickerRequest {
	accept: string;
	/** `null` when the input asks for a stored file rather than a fresh capture. */
	capture: string | null;
	multiple: boolean;
}

const nativeInputClick = HTMLInputElement.prototype.click;
let filePickerRequests: FilePickerRequest[] = [];

/**
 * Record the file inputs the app opens instead of letting them reach the OS,
 * answering each with `files` — or, when there are none, backing out of it as
 * if the user had dismissed the dialog.
 */
function interceptFilePickers(files: TestFileSpec[] = []): void {
	filePickerRequests = [];
	HTMLInputElement.prototype.click = function (this: HTMLInputElement) {
		if (this.type !== 'file') {
			nativeInputClick.call(this);
			return;
		}
		filePickerRequests.push({
			accept: this.accept,
			capture: this.getAttribute('capture'),
			multiple: this.multiple,
		});
		if (files.length === 0) {
			this.dispatchEvent(new Event('cancel'));
			return;
		}
		Object.defineProperty(this, 'files', {
			value: specsToDataTransfer(files).files,
			configurable: true,
		});
		this.dispatchEvent(new Event('change'));
	};
}

/** Restore file inputs and return what `interceptFilePickers` recorded. */
function collectFilePickers(): FilePickerRequest[] {
	HTMLInputElement.prototype.click = nativeInputClick;
	return filePickerRequests;
}

/** Drag a message row start-to-end far enough to trigger swipe-to-reply, and
 * report whether the gesture claimed the drag — observed synchronously through
 * touchmove's preventDefault. Synthesized as bare events with a `touches`
 * list: WebKit and Chromium disagree about constructing real `Touch` objects,
 * and the handler only reads coordinates. */
function swipeToReply(messageHash: string): boolean {
	const row = document.querySelector(
		`[data-message-hash="${messageHash}"] [data-testid="swipe-to-reply"]`,
	);
	if (!row) {
		throw new Error(`No swipeable row for message hash ${messageHash}`);
	}
	const sign = getComputedStyle(row).direction === 'rtl' ? -1 : 1;
	const startX = sign === 1 ? 40 : window.innerWidth - 40;
	const send = (type: string, x: number) => {
		const event = new Event(type, { bubbles: true, cancelable: true });
		Object.defineProperty(event, 'touches', {
			value: [{ clientX: x, clientY: 100 }],
		});
		return row.dispatchEvent(event);
	};
	send('touchstart', startX);
	send('touchmove', startX + sign * 20);
	const claimed = !send('touchmove', startX + sign * 100);
	send('touchend', startX + sign * 100);
	return claimed;
}

/** Comfortably past the 500ms threshold in the app's `longpress` action. */
const LONG_PRESS_MS = 700;

/** Dispatch one touch event at the centre of the element matching `selector`. */
function dispatchTouch(selector: string, gesture: 'touchstart' | 'touchend') {
	const element = document.querySelector<HTMLElement>(selector);
	if (!element) throw new Error(`No element matching ${selector}`);
	const rect = element.getBoundingClientRect();
	const touch = new Touch({
		identifier: 1,
		target: element,
		clientX: rect.left + rect.width / 2,
		clientY: rect.top + rect.height / 2,
	});
	const down = gesture === 'touchstart';
	element.dispatchEvent(
		new TouchEvent(gesture, {
			bubbles: true,
			cancelable: true,
			touches: down ? [touch] : [],
			targetTouches: down ? [touch] : [],
			changedTouches: [touch],
		}),
	);
}

/** Hold a touch on the element matching `selector` past the app's long-press
 * threshold, then lift it — the gesture a mobile user makes to open a context
 * menu. The app starts its own timer off `touchstart`, so the hold has to
 * happen between the two events. A selector rather than an element: the page
 * can re-render during the hold, and the gesture fails when what it pressed
 * is gone by the time it lifts. */
async function longPress(selector: string): Promise<void> {
	dispatchTouch(selector, 'touchstart');
	await new Promise(resolve => setTimeout(resolve, LONG_PRESS_MS));
	dispatchTouch(selector, 'touchend');
}

export const testUtils = {
	/** The app's own `isMobile`, so specs branch on the UI it actually mounts. */
	isMobile,
	longPress,
	simulateUpdate,
	hasText,
	disableP2p,
	clearNotifications,
	resetToFirstLaunch,
	showKeyboard,
	pasteFiles,
	pasteNoisePhoto,
	pasteUnreadablePhoto,
	pasteUnreadableFile,
	pickFilesInto,
	dragFilesOver,
	dropFiles,
	injectVoiceMessage,
	injectRecordedVoiceMessage,
	voiceSeekFraction,
	voiceProgress,
	failNextVoiceLoad,
	recordMediaDownloads,
	photoDownloadMs,
	connectionStatus,
	recordConnectionStatus,
	connectionStatusHistory,
	recordPhotoVisibility,
	photoVisibilityHistory,
	recordMessageStatuses,
	recordedMessageStatuses,
	interceptFilePickers,
	collectFilePickers,
	/** E2E override for the composer's recent-photos strip; left undefined unless
	 * a spec injects fake photos (the native library is unavailable in tests). */
	recentPhotos: undefined as RecentPhotosTestData | undefined,
	forceBlobError,
	nextPaint,
	swipeToReply,
	myDeviceId: (): Promise<string> => invokeAfterSetup('my_device_id'),
	/** Wi-Fi control on phones (tauri-plugin-wifi): the networks the app
	 * added, and the one it is on, which is all a desktop can read. */
	wifi: {
		network: wifi.network,
		addedSsids: wifi.addedSsids,
		add: wifi.add,
		requestJoin: wifi.requestJoin,
		forget: wifi.forget,
		/** Start a join request and report on it through `requestJoinOutcome`:
		 * on iOS the request sits behind a system "join?" alert that blocks the
		 * webview, so a driver cannot both await it and answer the alert. */
		startRequestJoin(ssid: string, passphrase: string): void {
			requestJoinOutcomes.delete(ssid);
			wifi.requestJoin(ssid, passphrase).then(
				() => requestJoinOutcomes.set(ssid, 'ok'),
				e => requestJoinOutcomes.set(ssid, String(e)),
			);
		},
		/** 'ok' once the `startRequestJoin` for `ssid` is on the network, its
		 * error once it failed, null while it is still going. */
		requestJoinOutcome: (ssid: string): string | null =>
			requestJoinOutcomes.get(ssid) ?? null,
	},
	/** Resolve a paraglide message in the current locale (set by registerTestUtils). */
	tr<K extends MessageKey>(key: K, _params?: MessageParams<K>): string {
		throw new Error(
			`tr(${JSON.stringify(key)}) called before registerTestUtils provided messages`,
		);
	},
	/** Paraglide setLocale — set by registerTestUtils from +layout.svelte. */
	setLocale: (_locale: string) => {},
	/** SvelteKit goto — set by registerTestUtils from +layout.svelte. */
	goto: (_path: string) => Promise.resolve() as Promise<void>,
	/** Enable preview features — set by registerTestUtils from +layout.svelte. */
	enablePreviewFeatures: (): void => {
		throw new Error(
			'enablePreviewFeatures called before registerTestUtils provided the callback',
		);
	},
	/** Dispatch a deep link URL through the app's full routing logic. */
	handleDeepLink: (_url: string): void => {
		throw new Error(
			'handleDeepLink called before registerTestUtils provided the callback',
		);
	},
};

declare global {
	interface Window {
		__test: typeof testUtils;
	}
}

export function registerTestUtils(
	goto?: (path: string) => Promise<void>,
	setLocale?: (locale: string) => void,
	messages?: Messages,
	enablePreviewFeatures?: () => void,
	handleDeepLink?: (url: string) => void,
) {
	window.__test = testUtils;
	if (enablePreviewFeatures) {
		testUtils.enablePreviewFeatures = enablePreviewFeatures;
	}
	if (handleDeepLink) {
		testUtils.handleDeepLink = handleDeepLink;
	}
	if (goto) {
		testUtils.goto = goto;
	}
	if (setLocale) {
		testUtils.setLocale = setLocale;
	}
	if (messages) {
		testUtils.tr = <K extends MessageKey>(
			key: K,
			params?: MessageParams<K>,
		): string => {
			const message = messages[key] as
				| ((inputs: MessageParams<K>) => string)
				| undefined;
			if (!message) {
				throw new Error(`tr: missing paraglide message for key "${key}"`);
			}
			const value = message((params ?? {}) as MessageParams<K>);
			if (!value) {
				throw new Error(`tr: paraglide message for key "${key}" is empty`);
			}
			return value;
		};
	}
}
