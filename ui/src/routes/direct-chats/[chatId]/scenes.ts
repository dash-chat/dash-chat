import { field, hold, scene, untilAToastShows } from '$lib/scenes';
import {
	ALICE,
	BOB,
	EVE,
	ME,
	STRANGER,
	TINY_PNG_BYTES,
	demoBackend,
	directChatId,
	directChatPath,
	pasteIntoComposer,
} from '$lib/scenes/demo-world';
import type { Page } from '@playwright/test';
import {
	type MockBackend,
	file,
	minutesAgo,
	mockOpReference,
	photo,
	voiceNote,
} from 'dash-chat-mock';

import { tid } from '../../../../tests/selectors';

const chat = directChatPath(ALICE);
const request = directChatPath(EVE);

/** Press the record button and keep it down, as a thumb does. */
async function pressAndHoldRecord(page: Page): Promise<void> {
	// A synthetic pointer is not one the browser can capture.
	await page.evaluate(() => {
		Element.prototype.setPointerCapture = () => {};
	});
	await page
		.locator(`${tid('message-input-voice-record')}:visible`)
		.first()
		.dispatchEvent('pointerdown', {
			pointerId: 1,
			pointerType: 'touch',
			clientX: 300,
			clientY: 800,
		});
}

async function openFirstPhoto(page: Page): Promise<void> {
	await page
		.getByTestId('message-attachment-photos')
		.first()
		.getByRole('button')
		.first()
		.click();
}

function backendWithMediaMessages(): MockBackend {
	const backend = demoBackend();
	const chatId = directChatId(ALICE);
	backend.textMessage(ALICE, chatId, '', minutesAgo(4), {
		media: [file('trail-map.pdf', 'application/pdf', 482_000)],
	});
	backend.textMessage(ME, chatId, '', minutesAgo(3), {
		media: [voiceNote(7_000)],
	});
	backend.textMessage(ALICE, chatId, 'From the summit', minutesAgo(2), {
		media: [photo('summit.jpg'), photo('lake.jpg')],
	});
	return backend;
}

scene('direct-chat', { backend: demoBackend, route: chat });

scene('ipad-direct-chat-drafting', {
	backend: demoBackend,
	route: chat,
	device: 'ipad',
	prepare: async page => {
		await page
			.getByTestId('message-input-textarea')
			.first()
			.fill('See you there!');
	},
});

scene('direct-chat-edited-deleted-reacted', {
	backend: () => {
		const backend = demoBackend();
		const chatId = directChatId(ALICE);
		const mine = backend.textMessage(ME, chatId, 'See you at 6', minutesAgo(4));
		backend.editMessage(ME, chatId, mine, 'See you at 7', minutesAgo(3));
		backend.react(ALICE, chatId, mine, '👍', minutesAgo(2));
		const theirs = backend.textMessage(
			ALICE,
			chatId,
			'Wrong chat',
			minutesAgo(2),
		);
		backend.deleteForEveryone(ALICE, chatId, [theirs], minutesAgo(1));
		const retracted = backend.textMessage(
			ME,
			chatId,
			'Never mind',
			minutesAgo(1),
		);
		backend.deleteForEveryone(ME, chatId, [retracted], minutesAgo(0));
		return backend;
	},
	route: chat,
});

scene('direct-chat-blocked', {
	backend: () => {
		const backend = demoBackend();
		backend.block(ALICE, minutesAgo(1));
		return backend;
	},
	route: chat,
});

scene('direct-chat-reply-and-long-message', {
	backend: () => {
		const backend = demoBackend();
		const chatId = directChatId(ALICE);
		const question = backend.textMessage(
			ALICE,
			chatId,
			'What should I bring?',
			minutesAgo(4),
		);
		backend.textMessage(
			ME,
			chatId,
			`Here is the full list. ${'Water, snacks, a map, sunscreen, a hat. '.repeat(30)}`,
			minutesAgo(3),
			{ reply: question },
		);
		return backend;
	},
	route: chat,
});

scene('message-sending', {
	backend: () => {
		const backend = demoBackend();
		backend.setWorld({ operationsReachMailboxes: false });
		backend.textMessage(
			ME,
			directChatId(ALICE),
			'Are you there?',
			minutesAgo(5),
		);
		return backend;
	},
	route: chat,
});

scene('message-unsent', {
	backend: () => {
		const backend = demoBackend();
		backend.setWorld({ operationsReachMailboxes: false });
		backend.textMessage(
			ME,
			directChatId(ALICE),
			'Are you there?',
			minutesAgo(0),
		);
		return backend;
	},
	route: chat,
});

scene('contact-request', { backend: demoBackend, route: request });

scene('accept-contact-request-dialog', {
	backend: demoBackend,
	route: request,
	prepare: async page => {
		await page.getByTestId('direct-chat-accept-btn').first().click();
	},
});

for (const tip of [1, 2, 3, 4, 5]) {
	scene(`security-tips-${tip}`, {
		backend: demoBackend,
		route: request,
		prepare: async page => {
			await page.getByTestId('direct-chat-security-tips').first().click();
			for (let turned = 1; turned < tip; turned++) {
				await page.getByTestId('security-tips-next').first().click();
			}
		},
	});
}

scene('message-actions', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await hold(page, 'message-from-me');
	},
});

scene('delete-message-dialog', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await hold(page, 'message-from-me');
		await page.getByTestId('message-action-delete').first().click();
	},
});

scene('ios-direct-chat', {
	backend: demoBackend,
	route: chat,
	device: 'iphone',
});

scene('message-editing', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await hold(page, 'message-from-me');
		await page.getByTestId('message-action-edit').first().click();
	},
});

scene('discard-draft-dialog', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await field(page, 'message-input-textarea').fill('Draft in progress');
		await hold(page, 'message-from-me');
		await page.getByTestId('message-action-edit').first().click();
	},
});

scene('message-replying', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await hold(page, 'message-from-me');
		await page.getByTestId('message-action-reply').first().click();
	},
});

scene('message-reactions', {
	backend: () => {
		const backend = demoBackend();
		const chatId = directChatId(ALICE);
		const mine = backend.textMessage(ME, chatId, 'Shall we go?', minutesAgo(4));
		backend.react(ALICE, chatId, mine, '👍', minutesAgo(3));
		backend.react(ME, chatId, mine, '👍', minutesAgo(2));
		return backend;
	},
	route: chat,
	prepare: async page => {
		await page.getByTestId('reaction-chip-👍').first().click();
	},
});

scene('direct-chat-media', {
	backend: backendWithMediaMessages,
	route: chat,
});

scene('attach-panel', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
	},
});

scene('search-results', {
	backend: demoBackend,
	route: `${chat}?search=true`,
	prepare: async page => {
		await page.getByTestId('message-from-me').first().waitFor();
		await field(page, 'direct-chat-search-input').fill('offline');
	},
});

scene('search-no-results', {
	backend: demoBackend,
	route: `${chat}?search=true`,
	prepare: async page => {
		await field(page, 'direct-chat-search-input').fill('zzzz');
	},
});

scene('direct-chat-reported', {
	backend: () => {
		const backend = demoBackend();
		backend.block(ALICE, minutesAgo(3));
		backend.unblock(ALICE, minutesAgo(2));
		backend.report(ALICE, minutesAgo(1));
		return backend;
	},
	route: chat,
});

scene('desktop-direct-chat', {
	backend: demoBackend,
	route: chat,
	device: 'desktop',
});

scene('desktop-message-toolbar', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.getByTestId('message-from-me').first().hover();
	},
	device: 'desktop',
});

scene('photo-lightbox', {
	backend: backendWithMediaMessages,
	route: chat,
	prepare: openFirstPhoto,
});

scene('error-voice-play', {
	backend: backendWithMediaMessages,
	route: chat,
	prepare: async page => {
		await page.getByTestId('voice-play-button').first().click();
	},
});

scene('staged-photo', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'summit.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES },
		]);
	},
});

scene('staged-file', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'trail-map.pdf', mimeType: 'application/pdf', size: 2048 },
		]);
	},
});

scene('error-attachment-too-large', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{
				name: 'film.bin',
				mimeType: 'application/octet-stream',
				size: 17 * 1024 * 1024,
			},
		]);
		// The composer's own send button is under the page the file is staged on.
		await page
			.getByTestId('staged-media-page')
			.getByTestId('message-input-send')
			.click();
		await untilAToastShows(page);
	},
});

scene('error-one-file-at-a-time', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'a.pdf', mimeType: 'application/pdf', size: 2048 },
			{ name: 'b.pdf', mimeType: 'application/pdf', size: 2048 },
		]);
	},
});

scene('error-files-with-photos', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'a.pdf', mimeType: 'application/pdf', size: 2048 },
			{ name: 'summit.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES },
		]);
	},
});

scene('error-too-many-attachments', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(
			page,
			Array.from({ length: 40 }, (_, index) => ({
				name: `photo-${index}.png`,
				mimeType: 'image/png',
				bytes: TINY_PNG_BYTES,
			})),
		);
		await untilAToastShows(page);
	},
});

scene('error-damaged-photo', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{
				name: 'damaged.jpg',
				mimeType: 'image/jpeg',
				bytes: [255, 216, 255],
			},
		]);
		await untilAToastShows(page);
	},
});

scene('error-unreadable-photo', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.getByTestId('message-input-textarea').first().waitFor();
		await page.evaluate(() => window.__test.pasteUnreadablePhoto('withdrawn'));
		await untilAToastShows(page);
	},
});

scene('error-unreadable-file', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.getByTestId('message-input-textarea').first().waitFor();
		await page.evaluate(() =>
			window.__test.pasteUnreadableFile('withdrawn.txt'),
		);
		await untilAToastShows(page);
	},
});

scene('error-sending-message', {
	backend: () => {
		const backend = demoBackend();
		backend.fails('send_message');
		return backend;
	},
	route: chat,
	prepare: async page => {
		await field(page, 'message-input-textarea').fill('On my way');
		await page.getByTestId('message-input-send').first().click();
	},
});

scene('recent-photos-permission', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = { permission: 'prompt', photos: [] };
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
	},
});

scene('ios-recent-photos-no-access', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = { permission: 'denied', photos: [] };
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
	},
	device: 'iphone',
});

scene('direct-chat-yesterday', {
	backend: () => {
		const backend = demoBackend();
		backend.textMessage(ALICE, directChatId(BOB), 'unused', minutesAgo(0));
		backend.textMessage(
			ALICE,
			directChatId(ALICE),
			'Good night!',
			minutesAgo(26 * 60),
		);
		return backend;
	},
	route: chat,
});

scene('contact-request-with-messages', {
	backend: () => {
		const backend = demoBackend();
		for (const [message, age] of [
			['Hi, we met at the meetup', 9],
			['Is this the right number?', 8],
		] as const) {
			backend.textMessage(EVE, directChatId(EVE), message, minutesAgo(age));
		}
		return backend;
	},
	route: request,
});

scene('direct-chat-scrolled-up', {
	backend: () => {
		const backend = demoBackend();
		for (let index = 0; index < 40; index++) {
			backend.textMessage(
				ALICE,
				directChatId(ALICE),
				`Trail note ${index + 1}`,
				minutesAgo(4),
			);
		}
		return backend;
	},
	route: chat,
	prepare: async page => {
		await page.getByText('Trail note 40').waitFor();
		await page
			.getByTestId('direct-chat-scroll')
			.evaluate(scroll => scroll.scrollTo({ top: -100_000 }));
	},
});

scene('desktop-photo-lightbox', {
	backend: backendWithMediaMessages,
	route: chat,
	prepare: openFirstPhoto,
	device: 'desktop',
});

scene('desktop-staged-file', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'trail-map.pdf', mimeType: 'application/pdf', size: 2048 },
		]);
	},
	device: 'desktop',
});

scene('desktop-staged-photos', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await pasteIntoComposer(page, [
			{ name: 'summit.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES },
			{ name: 'lake.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES },
		]);
		await page.getByTestId('message-input-clear-attachments').waitFor();
	},
	device: 'desktop',
});

scene('direct-chat-waiting-for-profile', {
	backend: () => {
		const backend = demoBackend();
		backend.addContact(STRANGER, minutesAgo(1));
		return backend;
	},
	route: directChatPath(STRANGER),
});

scene('direct-chat-awaiting-acceptance', {
	backend: () => {
		const backend = demoBackend();
		backend.deviceGroupOperation(
			{
				type: 'PendingContactRequest',
				payload: {
					device_pubkey: STRANGER.deviceId,
					profile_name: 'Frank Moore',
					direct_chat_topic_id: directChatId(STRANGER),
				},
			},
			minutesAgo(1),
		);
		return backend;
	},
	route: directChatPath(STRANGER),
});

scene('direct-chat-undecryptable-message', {
	backend: () => {
		const backend = demoBackend();
		backend.undecryptableOperation(ALICE, directChatId(ALICE), minutesAgo(1));
		return backend;
	},
	route: chat,
});

scene('profile-names', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.getByTestId('direct-chat-name-not-verified').first().click();
	},
});

scene('message-delivered', {
	backend: () => {
		const backend = demoBackend();
		backend.setWorld({
			messageAcks: {
				[ME.deviceId]: {
					reference: mockOpReference(''),
					seq: Number.MAX_SAFE_INTEGER,
				},
			},
		});
		return backend;
	},
	route: chat,
});

scene('desktop-attach-menu', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
	},
	device: 'desktop',
});

scene('desktop-drop-files', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		// The overlay only hears drags once the composer it lives in is mounted.
		await page.getByTestId('message-input-textarea').first().waitFor();
		await page.evaluate(() =>
			window.__test.dragFilesOver([
				{ name: 'trail-map.pdf', mimeType: 'application/pdf', size: 2048 },
			]),
		);
		await page.getByTestId('media-drop-overlay').waitFor();
	},
	device: 'desktop',
});

scene('desktop-photo-lightbox-second', {
	backend: backendWithMediaMessages,
	route: chat,
	prepare: async page => {
		await openFirstPhoto(page);
		await page.getByTestId('lightbox-next').first().click();
	},
	device: 'desktop',
});

scene('direct-chat-media-missing', {
	backend: () => {
		const backend = backendWithMediaMessages();
		backend.setWorld({ mediaMissing: true });
		return backend;
	},
	route: chat,
});

scene('voice-message-playing', {
	backend: backendWithMediaMessages,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			HTMLMediaElement.prototype.play = function (this: HTMLMediaElement) {
				this.dispatchEvent(new Event('play'));
				return Promise.resolve();
			};
		});
		await page.getByTestId('voice-play-button').first().click();
	},
});

scene('recent-photos-denied', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = { permission: 'prompt', photos: [] };
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
		await page.getByTestId('message-input-recent-photos-allow').first().click();
	},
});

scene('recent-photos-settings', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = { permission: 'prompt', photos: [] };
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
		await page.getByTestId('message-input-recent-photos-allow').first().click();
		await page.getByTestId('message-input-recent-photos-allow').first().click();
	},
});

scene('error-downloading-file', {
	backend: () => {
		const backend = backendWithMediaMessages();
		backend.setWorld({ mediaMissing: true });
		return backend;
	},
	route: chat,
	prepare: async page => {
		await page.getByTestId('message-attachment-file').first().click();
	},
});

scene('error-loading-recent-photos', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = {
				permission: 'granted',
				get photos(): never {
					throw new Error('the photo library cannot be read');
				},
			};
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
	},
});

scene('error-adding-recent-photo', {
	backend: demoBackend,
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__test.recentPhotos = {
				permission: 'granted',
				photos: [
					{
						id: 'gone',
						name: 'gone.png',
						mimeType: 'image/png',
						dataUrl: 'http://localhost:1/gone.png',
					},
				],
			};
		});
		await page
			.getByTestId('message-input-attach')
			.filter({ visible: true })
			.click();
		await page.getByTestId('message-input-recent-photo-0').first().click();
		await untilAToastShows(page);
	},
});

scene('voice-recording', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('plugin:audio-recorder|check_permission', {
			granted: true,
		});
		return backend;
	},
	route: chat,
	prepare: pressAndHoldRecord,
});

scene('error-microphone-not-allowed', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('plugin:audio-recorder|check_permission', {
			granted: false,
		});
		return backend;
	},
	route: chat,
	prepare: async page => {
		await pressAndHoldRecord(page);
		await untilAToastShows(page);
	},
});

scene('error-recording-voice', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('plugin:audio-recorder|check_permission', {
			granted: true,
		});
		backend.fails('plugin:audio-recorder|start_recording');
		return backend;
	},
	route: chat,
	prepare: async page => {
		await pressAndHoldRecord(page);
		await untilAToastShows(page);
	},
});

scene('desktop-file-saved', {
	backend: () => {
		const backend = backendWithMediaMessages();
		backend.answers('plugin:dialog|save', '/home/me/trail-map.pdf');
		return backend;
	},
	route: chat,
	prepare: async page => {
		await page.evaluate(() => {
			window.__TAURI_INTERNALS__!.preview = false;
		});
		await page.getByTestId('message-attachment-file').first().click();
		await untilAToastShows(page);
	},
	device: 'desktop',
});

scene('desktop-photo-saved', {
	backend: () => {
		const backend = backendWithMediaMessages();
		backend.answers('plugin:dialog|save', '/home/me/summit.jpg');
		return backend;
	},
	route: chat,
	prepare: async page => {
		await openFirstPhoto(page);
		await page.evaluate(() => {
			window.__TAURI_INTERNALS__!.preview = false;
		});
		await page.getByTestId('lightbox-save').first().click();
		await untilAToastShows(page);
	},
	device: 'desktop',
});
