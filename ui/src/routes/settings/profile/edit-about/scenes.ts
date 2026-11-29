import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('edit-about', {
	backend: demoBackend,
	route: '/settings/profile/edit-about',
});
