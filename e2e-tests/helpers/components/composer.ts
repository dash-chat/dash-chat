import type { RecordedVoiceMessage } from '../../../ui/tests/setup-utils';
import type { Agent } from '../../setup/setup-agents';
import { TINY_PNG_BYTES } from '../images';
import { TestHelper } from '../pages/test-helper';
import { tid } from '../selectors';
import { ASYNC_SCRIPT_TIMEOUT, SYNC_TIMEOUT } from '../timeouts';
import { RecentPhotosStrip } from './recent-photos-strip';

/** The shared message composer (text area + attachments) used by both
 * direct and group chats. */
export class Composer extends TestHelper {
	messageInput = this.el(tid('message-input-textarea'));
	sendButton = this.el(tid('message-input-send'));
	mediaPreview = this.el(tid('message-input-media-preview'));
	clearAttachments = this.el(tid('message-input-clear-attachments'));
	addMoreTile = this.el(tid('message-input-add-more'));
	editingBanner = this.el(tid('composer-editing-banner'));
	cancelEditButton = this.el(tid('composer-cancel-edit'));
	replyBanner = this.el(tid('composer-reply-banner'));
	replyPreview = this.el(tid('composer-reply-preview'));
	cancelReplyButton = this.el(tid('composer-cancel-reply'));
	discardDraftDialog = this.el(tid('composer-discard-draft-dialog'));
	discardDraftCancel = this.el(tid('composer-discard-draft-cancel'));
	discardDraftConfirm = this.el(tid('composer-discard-draft-confirm'));
	// Material keeps a second attach button inside the input, hidden (under
	// aria-hidden) while there is no draft.
	attachButton = this.el(
		`${tid('message-input-attach')}:not([aria-hidden="true"] *)`,
	);
	cameraButton = this.el(tid('message-input-camera'));
	/** Only rendered while the composer holds no content, so its absence is how
	 *  a staged draft shows up in the DOM. */
	voiceRecordButton = this.el(tid('message-input-voice-record'));
	mediaPanel = this.el(tid('message-input-media-panel'));
	recentPhotos = new RecentPhotosStrip(this.agent);

	attachMenuTrigger = this.el(tid('message-input-attach'));
	attachMenu = this.el(tid('message-input-attach-menu'));
	attachPhotosItem = this.el(tid('message-input-attach-photos'));
	attachFileItem = this.el(tid('message-input-attach-file'));
	stagedMediaPage = this.el(tid('staged-media-page'));
	private stagedSendSelector = `${tid('staged-media-page')} ${tid('message-input-send')}`;
	stagedSendButton = this.el(this.stagedSendSelector);
	stagedCaptionInput = this.el(
		`${tid('staged-media-page')} ${tid('message-input-textarea')}`,
	);

	removeAttachmentButton(index: number) {
		return this.agent.$(tid(`message-input-remove-attachment-${index}`));
	}

	/** The text currently in the composer. Read off the DOM property rather
	 * than with `getValue()`: on a mobile session that reads the `value`
	 * attribute, which a `<textarea>` does not have. */
	inputText(): Promise<string> {
		return this.agent.execute(
			(sel: string) =>
				document.querySelector<HTMLTextAreaElement>(sel)?.value ?? '',
			tid('message-input-textarea'),
		);
	}

	/** Wait for the staged-media UI (the inline preview on desktop, the
	 * full-screen staged-media page on mobile) to hold every photo of the
	 * batch: send is refused while any is still being prepared. */
	async waitForStagedMedia(): Promise<void> {
		await this.agent.waitUntil(
			async () =>
				((await this.mediaPreview.isExisting()) ||
					(await this.stagedMediaPage.isExisting())) &&
				!(await this.agent.$(tid('staged-photo-pending')).isExisting()),
			{ timeout: 5_000, timeoutMsg: 'Staged media UI did not appear' },
		);
	}

	/** Close the mobile staged-media page, discarding the staged draft. Android
	 * has no close button — popping the history entry is the hardware-back path
	 * that works on every mobile platform. */
	private async closeStagedMediaPage(): Promise<void> {
		await this.agent.execute(() => history.back());
		await this.stagedMediaPage.waitForExist({ reverse: true });
	}

	/** Open the mobile media panel via the attach button. Returns false when the
	 * panel isn't available (desktop user agents show the MediaMenu instead). */
	async openMediaPanel(): Promise<boolean> {
		await this.attachButton.click();
		try {
			await this.mediaPanel.waitForExist({ timeout: 2_000 });
			return true;
		} catch {
			return false;
		}
	}

	/**
	 * Open the desktop attach dropdown by clicking its trigger. The dropdown
	 * renders only on non-mobile builds (which CI is), where it replaces the
	 * mobile media panel. Resolves once the Photos item is visible.
	 */
	async openAttachMenu(): Promise<void> {
		await this.attachMenuTrigger.click();
		await this.attachPhotosItem.waitForDisplayed();
	}

	/** Close the attach dropdown by toggling its trigger. */
	async closeAttachMenu(): Promise<void> {
		await this.attachMenuTrigger.click();
		await this.attachPhotosItem.waitForDisplayed({ reverse: true });
	}

	/**
	 * Trimmed label of an attach-menu item, read via `textContent`. The items
	 * are `wa-dropdown-item` web components whose label is a slotted text node,
	 * and WebKitGTK's WebDriver `getText` returns empty for such hosts.
	 */
	async attachItemLabel(item: 'photos' | 'file'): Promise<string> {
		const testid =
			item === 'photos'
				? 'message-input-attach-photos'
				: 'message-input-attach-file';
		return this.agent.execute(
			(sel: string) => document.querySelector(sel)?.textContent?.trim() ?? '',
			tid(testid),
		);
	}

	/**
	 * Stage a single synthesized 1×1 PNG named `${label}.png` so a later send can
	 * be matched with `waitForPhotoMessage(label)`. Injected through the paste
	 * pipeline — the native file picker can't be driven headlessly.
	 */
	async attachPhotos(label: string): Promise<void> {
		await this.pastePhotos(label);
	}

	/** Attach a single non-image file to the composer. */
	async attachFile(
		name = 'notes.txt',
		contents = 'hello from e2e',
		mimeType = 'text/plain',
	): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(n: string, c: string, m: string) => {
				const bytes = Array.from(new TextEncoder().encode(c));
				window.__test.pasteFiles([{ name: n, mimeType: m, bytes }]);
			},
			name,
			contents,
			mimeType,
		);
		await this.waitForStagedMedia();
	}

	/** Attach a zero-filled file of exactly `sizeBytes`. */
	async attachFileOfSize(sizeBytes: number, name = 'big.bin'): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(size: number, n: string) => {
				window.__test.pasteFiles([
					{ name: n, mimeType: 'application/octet-stream', size },
				]);
			},
			sizeBytes,
			name,
		);
		await this.waitForStagedMedia();
	}

	/** Stage a synthesized noise JPEG named `${label}.jpg` at the given pixel
	 * size. Encoding is async in the page, so the staged-media wait is what
	 * confirms the paste actually landed. */
	async attachNoisePhoto(
		label: string,
		width: number,
		height: number,
	): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			async (name: string, w: number, h: number) => {
				await window.__test.pasteNoisePhoto({ name, width: w, height: h });
			},
			`${label}.jpg`,
			width,
			height,
		);
		await this.waitForStagedMedia();
	}

	/** Injects a ready-made WAV draft, since the WebKitGTK harness has no
	 * microphone. Pass a smaller `audioDurationMs` to simulate metadata that
	 * overshoots the real audio length. */
	async recordVoiceMessage(
		durationMs = 3000,
		audioDurationMs = durationMs,
	): Promise<void> {
		// The composer listens for the injected event from `onMount`, and a
		// CustomEvent dispatched before then is dropped with no trace.
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(ms: number, ams: number) => {
				window.__test.injectVoiceMessage(ms, ams);
			},
			durationMs,
			audioDurationMs,
		);
		// Confirm the draft actually landed. A dropped injection leaves the
		// composer empty, and `send()` then falls through to Enter — which types
		// a newline on mobile rather than sending — so the spec would fail much
		// later on a missing message instead of here on a missing draft.
		await this.voiceRecordButton.waitForDisplayed({
			reverse: true,
			timeoutMsg: 'Injected voice draft never landed in the composer',
		});
	}

	/** Injects a WAV through the real `transcode_voice_message` command, so the
	 * draft is genuine Ogg/Opus. Returns facts about the transcode to assert on. */
	async recordRealVoiceMessage(
		durationMs = 1000,
	): Promise<RecordedVoiceMessage> {
		await this.messageInput.waitForExist();
		// XCUITest does not await a promise returned from `execute`, so the
		// transcode's facts come back with every field undefined while the
		// injection itself still happens. Hand them to `executeAsync`'s callback
		// instead, with a script timeout the transcode fits in.
		await this.agent.setTimeout({ script: ASYNC_SCRIPT_TIMEOUT });
		// Both paths settle: a rejection is exactly what this helper exists to
		// report, and left unsettled it surfaces a minute later as a script
		// timeout naming nothing.
		const result = await this.agent.executeAsync<
			RecordedVoiceMessage | { failed: string },
			[number]
		>(
			(ms, done) =>
				void window.__test
					.injectRecordedVoiceMessage(ms)
					.then(done, err => done({ failed: String(err) })),
			durationMs,
		);
		// The driver handing back something other than what the script returned
		// is the very quirk above, and `in` on a primitive throws naming
		// nothing — which is the failure this is here to avoid.
		if (
			typeof result !== 'object' ||
			result === null ||
			Array.isArray(result)
		) {
			throw new Error(
				`the driver returned no transcode result (${String(result)})`,
			);
		}
		if ('failed' in result) throw new Error(result.failed);
		return result;
	}

	/** Paste a single synthesized PNG named `${label}.png` into the composer. */
	async pastePhotos(label: string): Promise<void> {
		await this.pastePhotoWithoutWaiting(label);
		await this.waitForStagedMedia();
	}

	/** Paste a photo named `${label}.png` without waiting for it to be staged,
	 * for a composer that is expected to refuse it. */
	async pastePhotoWithoutWaiting(label: string): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(pngBytes: number[], name: string) => {
				window.__test.pasteFiles([
					{ name: `${name}.png`, mimeType: 'image/png', bytes: pngBytes },
				]);
			},
			TINY_PNG_BYTES,
			label,
		);
	}

	/** Paste one batch of damaged `${label}.jpg` photos (a JPEG header with no
	 * image data) followed by valid `${label}.png` ones. Doesn't wait for
	 * anything to stage: the composer is expected to drop the damaged ones. */
	async pasteDamagedPhotos(
		damagedLabels: string[],
		validLabels: string[] = [],
	): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(pngBytes: number[], damaged: string[], valid: string[]) => {
				window.__test.pasteFiles([
					...damaged.map(name => ({
						name: `${name}.jpg`,
						mimeType: 'image/jpeg',
						bytes: [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46],
					})),
					...valid.map(name => ({
						name: `${name}.png`,
						mimeType: 'image/png',
						bytes: pngBytes,
					})),
				]);
			},
			TINY_PNG_BYTES,
			damagedLabels,
			validLabels,
		);
	}

	/** Paste a photo that decodes but can't be read. Doesn't wait for anything
	 * to stage: the composer is expected to drop it. */
	async pasteUnreadablePhoto(label: string): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(async (name: string) => {
			await window.__test.pasteUnreadablePhoto(name);
		}, `${label}.jpg`);
	}

	/** Paste a file that can't be read. Doesn't wait for anything to stage: the
	 * composer is expected to drop it. */
	async pasteUnreadableFile(name: string): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute((n: string) => {
			window.__test.pasteUnreadableFile(n);
		}, name);
	}

	/** Drop a single synthesized PNG named `${label}.png` onto the window. */
	async dropPhotos(label: string): Promise<void> {
		await this.messageInput.waitForExist();
		await this.agent.execute(
			(pngBytes: number[], name: string) => {
				window.__test.dropFiles([
					{ name: `${name}.png`, mimeType: 'image/png', bytes: pngBytes },
				]);
			},
			TINY_PNG_BYTES,
			label,
		);
		await this.waitForStagedMedia();
	}

	/** Type `text` and send it the way a user on this platform does — see
	 * `send()`. */
	async sendMessage(text: string): Promise<void> {
		// In direct chats the composer only mounts once the chat leaves the
		// pending state, which depends on the peer's profile syncing
		// peer-to-peer through the mailbox.
		await this.messageInput.waitForExist({ timeout: SYNC_TIMEOUT });
		await this.typeInto(tid('message-input-textarea'), text);
		await this.agent.pause(50);
		await this.sendAndWaitForClear(text);
	}

	/** Send what the composer holds and wait for the textarea to clear,
	 * sending once more if it has not: an operation arriving in the type→send
	 * window re-renders the composer and can swallow the keydown, and on a
	 * phone a tap aimed at the send button can land while the keyboard is
	 * still animating and miss it. A first send that is merely slow is waited
	 * out instead: once it lands, the send button turns back into the
	 * attachment one, and a retry tap would wait for it in vain. */
	async sendAndWaitForClear(text: string): Promise<void> {
		await this.markTextarea();
		await this.send();
		try {
			await this.agent.waitUntil(
				async () => (await this.textareaValue()) === '',
				{ timeout: 5_000 },
			);
		} catch {
			await this.agent.waitUntil(async () => !(await this.sendInFlight()), {
				timeoutMsg: `Sending "${text}" never finished`,
			});
			if ((await this.textareaValue()) === text) {
				await this.send();
				await this.agent.waitUntil(
					async () => (await this.textareaValue()) === '',
					{ timeoutMsg: `Composer did not clear after sending "${text}"` },
				);
			}
		}
		// A composer that was torn down and mounted again is empty too, without
		// having sent anything.
		if (!(await this.textareaIsMarked())) {
			throw new Error(`The composer was replaced while sending "${text}"`);
		}
	}

	private async markTextarea(): Promise<void> {
		await this.agent.execute((sel: string) => {
			document.querySelector(sel)?.setAttribute('data-e2e-sending', '');
		}, tid('message-input-textarea'));
	}

	private textareaIsMarked(): Promise<boolean> {
		return this.agent.execute(
			(sel: string) =>
				document.querySelector(sel)?.hasAttribute('data-e2e-sending') ?? false,
			tid('message-input-textarea'),
		);
	}

	/** Press Enter in the composer. Sends on desktop; on mobile the app leaves
	 * the key to the soft keyboard, which types a line break. */
	async pressEnter(): Promise<void> {
		await this.agent.execute((sel: string) => {
			const el = document.querySelector(sel) as HTMLTextAreaElement;
			el.focus();
			el.dispatchEvent(
				new KeyboardEvent('keydown', {
					key: 'Enter',
					code: 'Enter',
					bubbles: true,
					cancelable: true,
				}),
			);
		}, tid('message-input-textarea'));
	}

	/** Pixels between the bottom of the input bar and the bottom of the
	 * viewport. Anything but 0 means something scrolled the app shell out from
	 * under the composer. */
	bottomGap(): Promise<number> {
		return this.agent.execute((sel: string) => {
			const bar = document
				.querySelector(sel)
				?.closest('.message-input-bar') as HTMLElement | null;
			if (!bar) throw new Error('bottomGap: input bar not found');
			return Math.round(
				window.innerHeight - bar.getBoundingClientRect().bottom,
			);
		}, tid('message-input-textarea'));
	}

	/** The send button stays disabled, showing a spinner, from its click until
	 * the app has confirmed or failed the send. */
	private sendInFlight(): Promise<boolean> {
		return this.agent.execute(
			(sel: string) =>
				document.querySelector<HTMLButtonElement>(sel)?.disabled ?? false,
			tid('message-input-send'),
		);
	}

	private textareaValue(): Promise<string> {
		return this.agent.execute(
			(sel: string) =>
				(document.querySelector(sel) as HTMLTextAreaElement | null)?.value ??
				'',
			tid('message-input-textarea'),
		);
	}

	/** Type `text` into the composer textarea without sending. */
	async type(text: string): Promise<void> {
		await this.agent.execute(
			(sel: string, val: string) => {
				const el = document.querySelector(sel) as HTMLTextAreaElement;
				const setter = Object.getOwnPropertyDescriptor(
					HTMLTextAreaElement.prototype,
					'value',
				)!.set!;
				setter.call(el, val);
				el.dispatchEvent(new Event('input', { bubbles: true }));
				el.dispatchEvent(new Event('change', { bubbles: true }));
			},
			tid('message-input-textarea'),
			text,
		);
	}

	/** Send the composer content. With the mobile staged-media page open, its
	 * own send button must be used (the composer's is covered by the overlay
	 * and shares the same testid). Otherwise the send button only renders on
	 * mobile user agents, so on desktop (CI) dispatch Enter on the textarea
	 * the way a desktop user sends. Composer must already have content. */
	async send(): Promise<void> {
		if (await this.stagedMediaPage.isExisting()) {
			// The staged-media page's send button (the composer's is covered by the
			// overlay and shares its testid) sits in a virtual-keyboard-composited
			// surface, so a WDA native tap misses it — click it via the DOM instead.
			await this.domClick(this.stagedSendSelector);
			return;
		}
		if (await this.sendButton.isExisting()) {
			await this.sendButton.click();
			return;
		}
		await this.pressEnter();
	}

	/** Discard the staged draft: the preview's remove button on desktop,
	 * closing the staged-media page on mobile. */
	async removeDraft(): Promise<void> {
		if (await this.stagedMediaPage.isExisting()) {
			await this.closeStagedMediaPage();
			return;
		}
		await this.mediaPreview.$('button').click();
	}

	/** Discard every staged attachment: the clear-all button on desktop,
	 * closing the staged-media page on mobile. */
	async clearAll(): Promise<void> {
		if (await this.stagedMediaPage.isExisting()) {
			await this.closeStagedMediaPage();
			return;
		}
		await this.clearAttachments.click();
	}

	/** Remove the staged photo at `index`: the tile's remove button on desktop;
	 * on mobile select its thumbnail, then click its remove overlay. */
	async removeStagedPhoto(index: number): Promise<void> {
		if (await this.stagedMediaPage.isExisting()) {
			await this.agent.$(tid(`staged-media-thumb-${index}`)).click();
			await this.agent.$(tid(`staged-media-remove-${index}`)).click();
			return;
		}
		await this.removeAttachmentButton(index).click();
	}

	/** Focus the staged-media caption input and wait until the soft keyboard
	 * is up. The click alone raises the keyboard on iOS (user-initiated
	 * focus); on Android a WebDriver click focuses but does not reliably raise
	 * the IME, so it is summoned natively the way the app does (a no-op on
	 * iOS). */
	async focusStagedCaption(): Promise<void> {
		await this.stagedCaptionInput.click();
		await this.agent.execute(() => window.__test.showKeyboard());
		await this.agent.waitUntil(() => this.agent.isKeyboardShown(), {
			timeoutMsg: 'Keyboard did not open after focusing the caption input',
		});
	}

	/** Send from the staged-media page with the platform's most faithful
	 * gesture: a real WebDriver click, whose mousedown is what the footer's
	 * keepKeyboardOpen intercepts to stop the send button from stealing
	 * focus. On iOS a native tap misses the keyboard-composited footer, so
	 * the DOM click is the only option there — no mousedown, but the keyboard
	 * surviving the page close is still covered. */
	async sendFromStagedMediaPage(): Promise<void> {
		if ((this.agent as Agent).platform === 'ios') {
			await this.domClick(this.stagedSendSelector);
			return;
		}
		await this.stagedSendButton.click();
	}

	/** Whether the composer textarea currently holds focus. With the staged
	 * media page open this reads the composer's own textarea (the first match),
	 * not the staged caption input. */
	isInputFocused(): Promise<boolean> {
		return this.agent.execute(
			(sel: string) => document.activeElement === document.querySelector(sel),
			tid('message-input-textarea'),
		);
	}

	async hasMediaPreview(): Promise<boolean> {
		return (
			(await this.mediaPreview.isExisting()) ||
			(await this.stagedMediaPage.isExisting())
		);
	}

	/** Number of staged photos: preview thumbnails on desktop, carousel slides
	 * (page images minus thumbnail-strip images) on mobile. */
	async stagedPhotoCount(): Promise<number> {
		return this.agent.execute(
			(previewSel: string, pageSel: string, stripSel: string) => {
				const preview = document.querySelector(previewSel);
				if (preview) return preview.querySelectorAll('img').length;
				const page = document.querySelector(pageSel);
				if (!page) return 0;
				return (
					page.querySelectorAll('img').length -
					page.querySelectorAll(`${stripSel} img`).length
				);
			},
			tid('message-input-media-preview'),
			tid('staged-media-page'),
			tid('staged-media-strip'),
		);
	}

	/** Wait until exactly `expected` photos are staged in the preview. */
	async expectStagedPhotoCount(expected: number): Promise<void> {
		await this.agent.waitUntil(
			async () => (await this.stagedPhotoCount()) === expected,
			{
				timeoutMsg: `Expected ${expected} staged photos, got ${await this.stagedPhotoCount()}`,
			},
		);
	}
}
