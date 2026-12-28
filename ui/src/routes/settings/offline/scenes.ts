import { scene } from '$lib/scenes';
import { demoBackend } from '$lib/scenes/demo-world';
import type { MockBackend } from 'dash-chat-mock';

function backendWithBlockedHub(): MockBackend {
	const backend = demoBackend();
	backend.setSettings({ local_mailbox_enabled: true });
	backend.setWorld({
		lanBlocked: { error: 'host_unreachable' },
	});
	return backend;
}

scene('offline', { backend: demoBackend, route: '/settings/offline' });

scene('ios-offline-background-hub-sync', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('background_hub_sync', { network: null });
		return backend;
	},
	route: '/settings/offline',
	device: 'iphone',
});

scene('desktop-offline', {
	backend: demoBackend,
	route: '/settings/offline',
	device: 'desktop',
});

scene('ios-settings', {
	backend: demoBackend,
	route: '/settings',
	device: 'iphone',
});

scene('desktop-settings', {
	backend: demoBackend,
	route: '/settings',
	device: 'desktop',
});

scene('desktop-offline-hub-blocked', {
	backend: backendWithBlockedHub,
	route: '/settings/offline',
	device: 'desktop',
});

scene('linux-desktop-offline-hub-blocked', {
	backend: backendWithBlockedHub,
	route: '/settings/offline',
	device: 'linux-desktop',
});
