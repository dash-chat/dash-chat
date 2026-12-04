import { scene } from '$lib/scenes';
import {
	ALICE,
	BOB,
	CAROL,
	DAVE,
	GROUP_CHAT_ID,
	GROUP_CHAT_PATH,
	ME,
	STRANGER,
	backendWithMyGroup,
	demoBackend,
} from '$lib/scenes/demo-world';
import {
	MOCK_MAILBOX_DOWN,
	type MockBackend,
	minutesAgo,
} from 'dash-chat-mock';

function backendWithAlicesGroup(): MockBackend {
	const backend = demoBackend();
	backend.createGroup(GROUP_CHAT_ID, ALICE, [ALICE, BOB], minutesAgo(60));
	backend.addToGroup(GROUP_CHAT_ID, ALICE, ME, minutesAgo(50));
	backend.addToGroup(GROUP_CHAT_ID, ALICE, CAROL, minutesAgo(45));
	backend.promote(GROUP_CHAT_ID, ALICE, ME, minutesAgo(40));
	backend.promote(GROUP_CHAT_ID, ALICE, BOB, minutesAgo(35));
	backend.demote(GROUP_CHAT_ID, ALICE, BOB, minutesAgo(30));
	backend.demote(GROUP_CHAT_ID, ALICE, ME, minutesAgo(25));
	backend.removeFromGroup(GROUP_CHAT_ID, ALICE, BOB, minutesAgo(20));
	backend.removeFromGroup(GROUP_CHAT_ID, CAROL, CAROL, minutesAgo(15));
	backend.describeGroup(
		GROUP_CHAT_ID,
		'Book club',
		[ALICE, ME],
		[ALICE],
		minutesAgo(59),
	);
	return backend;
}

function backendWithAStrangersGroup(): MockBackend {
	const backend = demoBackend();
	backend.createGroup(GROUP_CHAT_ID, STRANGER, [STRANGER, BOB], minutesAgo(60));
	backend.addToGroup(GROUP_CHAT_ID, STRANGER, ME, minutesAgo(50));
	backend.promote(GROUP_CHAT_ID, STRANGER, ME, minutesAgo(40));
	backend.demote(GROUP_CHAT_ID, STRANGER, ME, minutesAgo(35));
	backend.removeFromGroup(GROUP_CHAT_ID, STRANGER, BOB, minutesAgo(30));
	backend.textMessage(
		STRANGER,
		GROUP_CHAT_ID,
		'Welcome everyone',
		minutesAgo(20),
	);
	backend.describeGroup(
		GROUP_CHAT_ID,
		'Neighbours',
		[STRANGER, ME],
		[STRANGER],
		minutesAgo(59),
	);
	return backend;
}

scene('group-chat-with-strangers', {
	backend: backendWithAStrangersGroup,
	route: GROUP_CHAT_PATH,
});

scene('group-chat-removed-by-a-stranger', {
	backend: () => {
		const backend = backendWithAStrangersGroup();
		backend.removeFromGroup(GROUP_CHAT_ID, STRANGER, ME, minutesAgo(5));
		return backend;
	},
	route: GROUP_CHAT_PATH,
});

scene('group-chat-i-left', {
	backend: () => {
		const backend = backendWithAlicesGroup();
		backend.removeFromGroup(GROUP_CHAT_ID, ME, ME, minutesAgo(5));
		return backend;
	},
	route: GROUP_CHAT_PATH,
});

scene('group-chat-peers-online', {
	backend: () => {
		const backend = backendWithMyGroup();
		backend.setWorld({
			mailboxes: {
				...backend.world.mailboxes,
				cloudMailbox: MOCK_MAILBOX_DOWN,
			},
			onlinePeers: [ALICE.agentId, DAVE.agentId],
		});
		return backend;
	},
	route: GROUP_CHAT_PATH,
});

scene('group-chat-as-admin', {
	backend: backendWithMyGroup,
	route: GROUP_CHAT_PATH,
});

scene('group-chat-as-member', {
	backend: backendWithAlicesGroup,
	route: GROUP_CHAT_PATH,
});

scene('group-chat-removed', {
	backend: () => {
		const backend = backendWithAlicesGroup();
		backend.removeFromGroup(GROUP_CHAT_ID, ALICE, ME, minutesAgo(5));
		backend.describeGroup(
			GROUP_CHAT_ID,
			'Book club',
			[ALICE],
			[ALICE],
			minutesAgo(59),
		);
		return backend;
	},
	route: GROUP_CHAT_PATH,
});

scene('group-chat-nobody-known', {
	backend: () => {
		const otherStranger = {
			agentId: '0a'.repeat(32),
			deviceId: '1a'.repeat(32),
		};
		const backend = backendWithAStrangersGroup();
		backend.removeFromGroup(
			GROUP_CHAT_ID,
			STRANGER,
			otherStranger,
			minutesAgo(10),
		);
		backend.removeFromGroup(
			GROUP_CHAT_ID,
			otherStranger,
			otherStranger,
			minutesAgo(8),
		);
		return backend;
	},
	route: GROUP_CHAT_PATH,
});
