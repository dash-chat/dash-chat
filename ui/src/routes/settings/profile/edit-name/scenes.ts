import { field, scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('edit-name', {
	backend: demoBackend,
	route: '/settings/profile/edit-name',
});

scene('error-saving-profile', {
	backend: () => {
		const backend = demoBackend();
		backend.fails('set_profile', 'AuthorOperation');
		return backend;
	},
	route: '/settings/profile/edit-name',
	prepare: async page => {
		await field(page, 'edit-name-name').fill('Robin');
		await page.getByTestId('edit-name-save-btn').first().click();
	},
});
