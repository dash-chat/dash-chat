import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('help', { backend: demoBackend, route: '/settings/help' });

scene('help-developer-mode-enabled', {
	backend: demoBackend,
	route: '/settings/help',
	prepare: async page => {
		for (let tap = 0; tap < 7; tap++) {
			await page.getByTestId('help-version').click();
		}
	},
});
