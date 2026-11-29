import { field, scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('new-message', { backend: demoBackend, route: '/new-message' });

scene('new-message-no-match', {
	backend: demoBackend,
	route: '/new-message',
	prepare: async page => {
		await field(page, 'new-message-search').fill('zzzz');
	},
});

scene('desktop-new-message-contact-menu', {
	backend: demoBackend,
	route: '/new-message',
	prepare: async page => {
		await page.getByTestId('new-message-contact-item').first().hover();
	},
	device: 'desktop',
});
