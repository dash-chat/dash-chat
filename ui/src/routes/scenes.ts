import { scene } from '$lib/scenes';
import {
	ALICE,
	BOB,
	CAROL,
	DAVE,
	backendWithOnlyMyProfile,
	demoBackend,
	directChatId,
	emptyBackend,
} from '$lib/scenes/demo-world';
import {
	MOCK_MAILBOX_DOWN,
	MOCK_MAILBOX_UNCONFIRMED,
	MOCK_MAILBOX_UP,
	type MockBackend,
	minutesAgo,
} from 'dash-chat-mock';

function connectingBackend(): MockBackend {
	const backend = demoBackend();
	backend.setWorld({
		mailboxes: {
			...backend.world.mailboxes,
			cloudMailbox: MOCK_MAILBOX_UNCONFIRMED,
		},
	});
	return backend;
}

function isolatedBackend(): MockBackend {
	const backend = demoBackend();
	backend.setWorld({
		mailboxes: { ...backend.world.mailboxes, cloudMailbox: MOCK_MAILBOX_DOWN },
	});
	return backend;
}

function localHubBackend(): MockBackend {
	const backend = demoBackend();
	backend.setWorld({
		mailboxes: {
			cloudMailbox: MOCK_MAILBOX_DOWN,
			localMailboxes: [MOCK_MAILBOX_UP],
		},
	});
	return backend;
}

function phoneToPhoneBackend(): MockBackend {
	const backend = demoBackend();
	backend.setWorld({
		mailboxes: { ...backend.world.mailboxes, cloudMailbox: MOCK_MAILBOX_DOWN },
		onlinePeers: [ALICE.agentId],
	});
	return backend;
}

function backendFailingToLoadChats(): MockBackend {
	const backend = demoBackend();
	backend.fails('get_group_chats');
	return backend;
}

scene('welcome', { backend: emptyBackend, route: '/' });

scene('create-profile', {
	backend: emptyBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('welcome-continue-btn').first().click();
	},
});

scene('home-empty', { backend: backendWithOnlyMyProfile, route: '/' });

scene('home', { backend: demoBackend, route: '/' });

scene('home-chat-summaries', {
	backend: () => {
		const backend = demoBackend();
		backend.chatOperation(
			ALICE.deviceId,
			directChatId(ALICE),
			{
				type: 'Message',
				payload: {
					message: '',
					media: ['summit', 'lake'].map((name, index) => ({
						kind: 'Photo' as const,
						name: `${name}.jpg`,
						mime_type: 'image/jpeg',
						size: 300_000,
						width: 1200,
						height: 900,
						hash: `a${index}`.repeat(32),
					})),
				},
			},
			minutesAgo(4),
		);
		backend.chatOperation(
			BOB.deviceId,
			directChatId(BOB),
			{
				type: 'Message',
				payload: {
					message: '',
					media: [
						{
							kind: 'VoiceNote',
							mime_type: 'audio/ogg',
							size: 12_000,
							duration_ms: 7_000,
							waveform: new Uint8Array(48),
							hash: 'b0'.repeat(32),
						},
					],
				},
			},
			minutesAgo(3),
		);
		const retracted = backend.textMessage(
			CAROL.deviceId,
			directChatId(CAROL),
			'Oops',
			minutesAgo(2),
		);
		backend.chatOperation(
			CAROL.deviceId,
			directChatId(CAROL),
			{ type: 'DeleteMessage', payload: { hashes: [retracted] } },
			minutesAgo(1),
		);
		backend.deviceGroupOperation(
			{ type: 'BlockAgent', payload: DAVE.agentId },
			minutesAgo(1),
		);
		return backend;
	},
	route: '/',
});

scene('ios-home', { backend: demoBackend, route: '/', device: 'iphone' });

scene('desktop-home', { backend: demoBackend, route: '/', device: 'desktop' });

scene('connection-modes', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('connection-modes-connecting', {
	backend: connectingBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('home-disconnected', { backend: isolatedBackend, route: '/' });

scene('connection-modes-isolated', {
	backend: isolatedBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('home-on-a-local-hub', { backend: localHubBackend, route: '/' });

scene('connection-modes-local-hub', {
	backend: localHubBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('connection-mode-local-hub-help', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-local-hub').first().click();
	},
});

scene('home-phone-to-phone', { backend: phoneToPhoneBackend, route: '/' });

scene('connection-modes-phone-to-phone', {
	backend: phoneToPhoneBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('connection-mode-phone-to-phone-help', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
});

scene('desktop-updater-available', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('available'));
	},
	device: 'desktop',
});

scene('desktop-updater-downloading', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('downloading'));
	},
	device: 'desktop',
});

scene('desktop-updater-ready', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('ready'));
	},
	device: 'desktop',
});

scene('desktop-updater-error', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('error'));
	},
	device: 'desktop',
});

scene('desktop-updater-misplaced', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('misplaced'));
	},
	device: 'desktop',
});

scene('desktop-updater-moving', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('moving'));
	},
	device: 'desktop',
});

scene('desktop-updater-move-error', {
	backend: demoBackend,
	route: '/',
	prepare: async page => {
		await page.evaluate(() => window.__test.simulateUpdate('moveError'));
	},
	device: 'desktop',
});

scene('error-loading-chats', {
	backend: backendFailingToLoadChats,
	route: '/',
});

scene('error-report-dialog', {
	backend: backendFailingToLoadChats,
	route: '/',
	prepare: async page => {
		await page.getByTestId('error-placeholder-send-report').first().click();
	},
});

scene('error-sending-error-report', {
	backend: () => {
		const backend = backendFailingToLoadChats();
		backend.fails('plugin:sentry-reporting|send_error_report');
		return backend;
	},
	route: '/',
	prepare: async page => {
		await page.getByTestId('error-placeholder-send-report').first().click();
		await page.getByTestId('send-error-report-confirm').first().click();
	},
});

scene('crash-report-dialog', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('plugin:sentry-reporting|pending_crash_report', true);
		return backend;
	},
	route: '/',
});
