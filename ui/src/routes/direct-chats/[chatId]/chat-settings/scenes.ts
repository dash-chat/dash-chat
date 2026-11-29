import { scene } from '$lib/scenes';
import { ALICE, demoBackend, directChatPath } from '$lib/scenes/demo-world';
import { type MockBackend, minutesAgo } from 'dash-chat-mock';

const settings = `${directChatPath(ALICE)}/chat-settings`;

function backendWithAliceBlocked(): MockBackend {
	const backend = demoBackend();
	backend.deviceGroupOperation(
		{ type: 'BlockAgent', payload: ALICE.agentId },
		minutesAgo(1),
	);
	return backend;
}

scene('chat-settings', { backend: demoBackend, route: settings });

scene('block-contact-dialog', {
	backend: demoBackend,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-block-btn').first().click();
	},
});

scene('report-contact-dialog', {
	backend: demoBackend,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-report-btn').first().click();
	},
});

scene('chat-settings-blocked', {
	backend: backendWithAliceBlocked,
	route: settings,
});

scene('unblock-contact-dialog', {
	backend: backendWithAliceBlocked,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-unblock-btn').first().click();
	},
});

scene('block-contact-result', {
	backend: demoBackend,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-block-btn').first().click();
		await page.getByTestId('block-contact-confirm').first().click();
	},
});

scene('unblock-contact-result', {
	backend: backendWithAliceBlocked,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-unblock-btn').first().click();
		await page.getByTestId('unblock-contact-confirm').first().click();
	},
});

scene('report-contact-result', {
	backend: demoBackend,
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-report-btn').first().click();
		await page.getByTestId('report-contact-confirm').first().click();
	},
});

scene('report-contact-failed', {
	backend: () => {
		const backend = demoBackend();
		backend.fails('report_contact');
		return backend;
	},
	route: settings,
	prepare: async page => {
		await page.getByTestId('chat-settings-report-btn').first().click();
		await page.getByTestId('report-contact-confirm').first().click();
	},
});
