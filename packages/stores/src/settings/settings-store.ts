import {
	type ReactiveFn,
	type ReactivePromise,
	reactive,
	relay,
} from 'signalium';
import { subscribe } from 'tauri-plugin-subscriptions';
import type { WifiNetwork } from 'tauri-plugin-wifi-api';

import type {
	ColorScheme,
	ColorSchemePreference,
	ISettingsClient,
	LanBlocked,
	Settings,
} from './settings-client.js';

export class SettingsStore {
	constructor(public client: ISettingsClient) {}

	private settings = reactive(() =>
		relay<Settings>(state => {
			this.client.getSettings().then(s => {
				state.value = s;
			});

			const unsubs = this.client.onSettingsUpdated(settings => {
				state.value = settings;
			});

			return unsubs;
		}),
	);

	colorSchemePreference: ReactiveFn<
		ReactivePromise<ColorSchemePreference>,
		[]
	> = reactive(() => this.client.colorSchemePreference());

	colorScheme = reactive((): ColorScheme => this.client.colorScheme());

	qrColor = reactive(async (): Promise<string | null> => {
		const settings = await this.settings();
		return settings.qr_color || null;
	});

	localMailboxEnabled = reactive(async () => {
		const settings = await this.settings();
		return settings.local_mailbox_enabled;
	});

	lanBlocked: ReactiveFn<ReactivePromise<LanBlocked | null>, []> = reactive(
		async () =>
			await subscribe<LanBlocked | null>('subscribe_to_lan_multicast_blocked'),
	);

	wifiNetwork: ReactiveFn<ReactivePromise<WifiNetwork>, []> = reactive(
		async () =>
			await subscribe<WifiNetwork>('plugin:wifi|subscribe_to_network'),
	);

	localHubBlocked: ReactiveFn<ReactivePromise<boolean>, []> = reactive(
		async () => {
			if (!(await this.localMailboxEnabled())) return false;
			return (await this.lanBlocked()) !== null;
		},
	);

	lanRouterEnabled = reactive(async () => {
		const settings = await this.settings();
		return settings.lan_router_enabled;
	});

	notificationsEnabled = reactive(async () => {
		const settings = await this.settings();
		return settings.notifications_enabled;
	});

	backgroundModeEnabled = reactive(async () => {
		const settings = await this.settings();
		return settings.background_mode_enabled;
	});

	developerModeEnabled = reactive(async () => {
		const settings = await this.settings();
		return settings.developer_mode_enabled;
	});

	async setColorSchemePreference(scheme: ColorSchemePreference): Promise<void> {
		await this.client.setColorSchemePreference(scheme);
	}

	async setQrColor(color: string): Promise<void> {
		await this.client.setSetting('qr_color', color);
	}

	async setBackgroundModeEnabled(enabled: boolean): Promise<void> {
		await this.client.setBackgroundModeEnabled(enabled);
	}

	async setLocalMailboxEnabled(enabled: boolean): Promise<void> {
		await this.client.setLocalMailboxEnabled(enabled);
	}

	async setLanRouterEnabled(enabled: boolean): Promise<void> {
		await this.client.setLanRouterEnabled(enabled);
	}

	async setNotificationsEnabled(enabled: boolean): Promise<void> {
		await this.client.setNotificationsEnabled(enabled);
	}

	async setDeveloperModeEnabled(enabled: boolean): Promise<void> {
		// The developer settings hold the only switch for the LAN router, so
		// nothing may keep it running once they are hidden.
		if (!enabled) await this.client.setLanRouterEnabled(false);
		await this.client.setDeveloperModeEnabled(enabled);
	}
}
