import { scene, untilAToastShows } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('account', { backend: demoBackend, route: '/settings/account' });

scene('delete-account-dialog', {
	backend: demoBackend,
	route: '/settings/account',
	prepare: async page => {
		await page.getByTestId('account-delete').first().click();
	},
});

scene('error-deleting-account', {
	backend: () => {
		const backend = demoBackend();
		backend.fails('delete_account');
		return backend;
	},
	route: '/settings/account',
	prepare: async page => {
		await page.getByTestId('account-delete').first().click();
		await page.getByTestId('account-delete-confirm').first().click();
		await untilAToastShows(page);
	},
});
