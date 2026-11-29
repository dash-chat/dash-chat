import { scene, untilAToastShows } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('notifications', {
	backend: demoBackend,
	route: '/settings/notifications',
});

scene('notifications-turned-on', {
	backend: demoBackend,
	route: '/settings/notifications',
	prepare: async page => {
		await page.getByTestId('notifications-toggle').locator('label').click();
	},
});

scene('error-notifications-not-allowed', {
	backend: demoBackend,
	route: '/settings/notifications',
	prepare: async page => {
		await page.evaluate(() =>
			Object.defineProperty(window, 'Notification', {
				value: {
					permission: 'denied',
					requestPermission: async () => 'denied',
				},
			}),
		);
		await page.getByTestId('notifications-toggle').locator('label').click();
		await untilAToastShows(page);
	},
});
