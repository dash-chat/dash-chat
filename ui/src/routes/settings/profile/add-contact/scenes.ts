import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('profile-add-contact', {
	backend: demoBackend,
	route: '/settings/profile/add-contact',
});
