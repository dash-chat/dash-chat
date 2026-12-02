import { field, scene } from '$lib/scenes';
import {
	ALICE,
	BOB,
	CAROL,
	DAVE,
	ME,
	STRANGER,
	backendWithOnlyMyProfile,
	demoBackend,
	directChatId,
	emptyBackend,
} from '$lib/scenes/demo-world';
import {
	MOCK_MAILBOX_DOWN,
	MOCK_MAILBOX_UNCONFIRMED,
	MOCK_MAILBOX_UP,
	MOCK_WIFI_NETWORK,
	type MockBackend,
	chatIdForDevices,
	minutesAgo,
	photo,
	voiceNote,
} from 'dash-chat-mock';
import type { LanBlocked } from 'dash-chat-stores';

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

function wifiWithoutInternetBackend(): MockBackend {
	const backend = isolatedBackend();
	backend.setWorld({ wifiNetwork: MOCK_WIFI_NETWORK });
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

function lanBlockedBackend(
	lanBlocked: LanBlocked,
	localNetworkPermissionGranted = true,
): () => MockBackend {
	return () => {
		const backend = isolatedBackend();
		backend.setWorld({ lanBlocked, localNetworkPermissionGranted });
		return backend;
	};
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

scene('work-in-progress', {
	backend: emptyBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('welcome-continue-btn').first().click();
	},
});

scene('stay-connected', {
	backend: emptyBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('welcome-continue-btn').first().click();
		await page.getByTestId('work-in-progress-continue-btn').first().click();
	},
});

scene('create-profile', {
	backend: emptyBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('welcome-continue-btn').first().click();
		await page.getByTestId('work-in-progress-continue-btn').first().click();
		await page.getByTestId('stay-connected-continue-btn').first().click();
	},
});

scene('home-empty', { backend: backendWithOnlyMyProfile, route: '/' });

scene('home', { backend: demoBackend, route: '/' });

scene('home-chat-summaries', {
	backend: () => {
		const backend = demoBackend();
		backend.textMessage(ALICE, directChatId(ALICE), '', minutesAgo(4), {
			media: [photo('summit.jpg'), photo('lake.jpg')],
		});
		backend.textMessage(BOB, directChatId(BOB), '', minutesAgo(3), {
			media: [voiceNote(7_000)],
		});
		const retracted = backend.textMessage(
			CAROL,
			directChatId(CAROL),
			'Oops',
			minutesAgo(2),
		);
		backend.deleteForEveryone(
			CAROL,
			directChatId(CAROL),
			[retracted],
			minutesAgo(1),
		);
		backend.block(DAVE, minutesAgo(1));
		backend.deviceGroupOperation(
			{
				type: 'PendingContactRequest',
				payload: {
					device_pubkey: STRANGER.deviceId,
					profile_name: 'Frank Moore',
					direct_chat_topic_id: chatIdForDevices(
						ME.deviceId,
						STRANGER.deviceId,
					),
				},
			},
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

scene('connection-modes-wifi-without-internet', {
	backend: wifiWithoutInternetBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('connection-mode-wifi-without-internet-help', {
	backend: wifiWithoutInternetBackend,
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page
			.getByTestId('connection-mode-wifi-without-internet')
			.first()
			.click();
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

scene('connection-modes-lan-blocked', {
	backend: lanBlockedBackend({ error: 'host_unreachable' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
});

scene('connection-mode-local-network-off-help', {
	backend: lanBlockedBackend({ error: 'permission_denied' }, false),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
});

scene('ios-connection-modes-local-network-off', {
	backend: lanBlockedBackend({ error: 'host_unreachable' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
	device: 'iphone',
});

scene('ios-connection-mode-local-network-off-help', {
	backend: lanBlockedBackend({ error: 'host_unreachable' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
	device: 'iphone',
});

scene('ios-connection-modes-vpn-kill-switch', {
	backend: lanBlockedBackend({
		error: 'network_unreachable',
		tunnel_active: true,
	}),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
	device: 'iphone',
});

scene('ios-connection-mode-vpn-kill-switch-help', {
	backend: lanBlockedBackend({
		error: 'network_unreachable',
		tunnel_active: true,
	}),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
	device: 'iphone',
});

scene('desktop-connection-mode-local-network-off-help', {
	backend: lanBlockedBackend({ error: 'host_unreachable' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
	device: 'desktop',
});

scene('linux-desktop-connection-mode-firewall-help', {
	backend: lanBlockedBackend({ error: 'permission_denied' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
		await page.getByTestId('connection-mode-phone-to-phone').first().click();
	},
	device: 'linux-desktop',
});

scene('linux-desktop-connection-modes-firewall', {
	backend: lanBlockedBackend({ error: 'permission_denied' }),
	route: '/',
	prepare: async page => {
		await page.getByTestId('connection-status').first().click();
	},
	device: 'linux-desktop',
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
