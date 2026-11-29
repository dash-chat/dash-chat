import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('settings', { backend: demoBackend, route: '/settings' });
