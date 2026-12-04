import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';

scene('developer', { backend: demoBackend, route: '/settings/developer' });
