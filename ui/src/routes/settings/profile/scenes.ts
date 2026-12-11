import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('profile', { backend: demoBackend, route: '/settings/profile' });
