import { scene } from '$lib/scenes';
import {
	ALICE,
	BOB,
	CAROL,
	DAVE,
	GROUP_CHAT_ID,
	GROUP_CHAT_PATH,
	ME,
	backendWithMyGroup,
} from '$lib/scenes/demo-world';
import { MOCK_MAILBOX_DOWN, minutesAgo } from 'dash-chat-mock';

const info = `${GROUP_CHAT_PATH}/info`;

scene('group-info', { backend: backendWithMyGroup, route: info });

scene('group-member-actions', {
	backend: backendWithMyGroup,
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-member-Alice').first().click();
	},
});

scene('group-make-admin-dialog', {
	backend: backendWithMyGroup,
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-member-Alice').first().click();
		await page.getByTestId('group-info-make-admin').first().click();
	},
});

scene('group-remove-member-dialog', {
	backend: backendWithMyGroup,
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-member-Alice').first().click();
		await page.getByTestId('group-info-remove-member').first().click();
	},
});

scene('leave-group-dialog', {
	backend: backendWithMyGroup,
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-leave').first().click();
	},
});

scene('group-edit', { backend: backendWithMyGroup, route: `${info}/edit` });

scene('group-add-members', {
	backend: backendWithMyGroup,
	route: `${info}/add-members`,
});

scene('home-with-group', { backend: backendWithMyGroup, route: '/' });

scene('error-leaving-group-as-only-admin', {
	backend: () => {
		const backend = backendWithMyGroup();
		backend.fails('leave_group', 'LastAdmin');
		return backend;
	},
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-leave').first().click();
		await page.getByTestId('group-info-leave-confirm').first().click();
	},
});

scene('error-leaving-group', {
	backend: () => {
		const backend = backendWithMyGroup();
		backend.fails('leave_group');
		return backend;
	},
	route: info,
	prepare: async page => {
		await page.getByTestId('group-info-leave').first().click();
		await page.getByTestId('group-info-leave-confirm').first().click();
	},
});

scene('group-info-peers-online', {
	backend: () => {
		const backend = backendWithMyGroup();
		backend.setWorld({
			mailboxes: {
				...backend.world.mailboxes,
				cloudMailbox: MOCK_MAILBOX_DOWN,
			},
			onlinePeers: [ALICE.agentId],
		});
		return backend;
	},
	route: info,
});

scene('group-add-members-none-left', {
	backend: () => {
		const backend = backendWithMyGroup();
		backend.describeGroup(
			GROUP_CHAT_ID,
			'Hiking club',
			[ME, ALICE, BOB, CAROL, DAVE],
			[ME],
			minutesAgo(1),
		);
		return backend;
	},
	route: `${info}/add-members`,
});
