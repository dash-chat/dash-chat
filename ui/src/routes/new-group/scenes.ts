import { scene } from '$lib/scenes';
import { backendWithOnlyMyProfile, demoBackend } from '$lib/scenes/demo-world';

scene('new-group-members', { backend: demoBackend, route: '/new-group' });

scene('new-group-info', {
	backend: demoBackend,
	route: '/new-group',
	prepare: async page => {
		await page.getByTestId('selectable-contact-item').first().click();
		await page.getByTestId('new-group-next').first().click();
	},
});

scene('ios-new-group-members', {
	backend: demoBackend,
	route: '/new-group',
	device: 'iphone',
});

scene('new-group-no-contacts', {
	backend: backendWithOnlyMyProfile,
	route: '/new-group',
});

scene('new-group-member-selected', {
	backend: demoBackend,
	route: '/new-group',
	prepare: async page => {
		await page.getByTestId('selectable-contact-item').first().click();
	},
});

scene('new-group-info-without-members', {
	backend: demoBackend,
	route: '/new-group',
	prepare: async page => {
		await page.getByTestId('new-group-next').first().click();
	},
});
