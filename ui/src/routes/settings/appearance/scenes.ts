import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('appearance', { backend: demoBackend, route: '/settings/appearance' });
