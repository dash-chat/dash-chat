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
	individual,
} from '$lib/scenes/demo-world';
import {
	MOCK_MAILBOX_DOWN,
	type MockBackend,
	minutesAgo,
} from 'dash-chat-mock';

function backendWithAlicesGroup(): MockBackend {
	const backend = demoBackend();
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{
			Create: {
				initial_members: [
					[individual(ALICE), null],
					[individual(BOB), null],
				],
			},
		},
		minutesAgo(60),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Add: { member: individual(ME), access: null } },
		minutesAgo(50),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Add: { member: individual(CAROL), access: null } },
		minutesAgo(45),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Promote: { member: individual(ME), access: null } },
		minutesAgo(40),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Promote: { member: individual(BOB), access: null } },
		minutesAgo(35),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Demote: { member: individual(BOB), access: null } },
		minutesAgo(30),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Demote: { member: individual(ME), access: null } },
		minutesAgo(25),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		ALICE,
		{ Remove: { member: individual(BOB) } },
		minutesAgo(20),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		CAROL,
		{ Remove: { member: individual(CAROL) } },
		minutesAgo(15),
	);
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
	backend.groupOperation(
		GROUP_CHAT_ID,
		STRANGER,
		{
			Create: {
				initial_members: [
					[individual(STRANGER), null],
					[individual(BOB), null],
				],
			},
		},
		minutesAgo(60),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		STRANGER,
		{ Add: { member: individual(ME), access: null } },
		minutesAgo(50),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		STRANGER,
		{ Promote: { member: individual(ME), access: null } },
		minutesAgo(40),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		STRANGER,
		{ Demote: { member: individual(ME), access: null } },
		minutesAgo(35),
	);
	backend.groupOperation(
		GROUP_CHAT_ID,
		STRANGER,
		{ Remove: { member: individual(BOB) } },
		minutesAgo(30),
	);
	backend.textMessage(
		STRANGER.deviceId,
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
		backend.groupOperation(
			GROUP_CHAT_ID,
			STRANGER,
			{ Remove: { member: individual(ME) } },
			minutesAgo(5),
		);
		return backend;
	},
	route: GROUP_CHAT_PATH,
});

scene('group-chat-i-left', {
	backend: () => {
		const backend = backendWithAlicesGroup();
		backend.groupOperation(
			GROUP_CHAT_ID,
			ME,
			{ Remove: { member: individual(ME) } },
			minutesAgo(5),
		);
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
		backend.groupOperation(
			GROUP_CHAT_ID,
			ALICE,
			{ Remove: { member: individual(ME) } },
			minutesAgo(5),
		);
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
		backend.groupOperation(
			GROUP_CHAT_ID,
			STRANGER,
			{ Remove: { member: individual(otherStranger) } },
			minutesAgo(10),
		);
		backend.groupOperation(
			GROUP_CHAT_ID,
			otherStranger,
			{ Remove: { member: individual(otherStranger) } },
			minutesAgo(8),
		);
		return backend;
	},
	route: GROUP_CHAT_PATH,
});
