import { scene } from '$lib/scenes';
import { TINY_PNG_BYTES, demoBackend } from '$lib/scenes/demo-world';

scene('edit-photo', {
	backend: demoBackend,
	route: '/settings/profile/edit-photo',
});

scene('edit-photo-text', {
	backend: demoBackend,
	route: '/settings/profile/edit-photo',
	prepare: async page => {
		await page.getByTestId('edit-photo-text').first().click();
	},
});

scene('edit-photo-chosen', {
	backend: demoBackend,
	route: '/settings/profile/edit-photo',
	prepare: async page => {
		await page.evaluate(
			picked => window.__test.interceptFilePickers(picked),
			[{ name: 'me.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES }],
		);
		await page.getByTestId('edit-photo-gallery').first().click();
	},
});
