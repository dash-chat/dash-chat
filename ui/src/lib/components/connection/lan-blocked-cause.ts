import { m } from '$lib/paraglide/messages.js';
import { isAndroid, isIos, isMac } from '$lib/utils/environment';
import { openMacosLocalNetworkSettings } from '$lib/utils/local-network-settings';
import { openAppSettings } from '@tauri-apps/plugin-barcode-scanner';
import type { LanBlocked } from 'dash-chat-stores';

export type LanBlockedCause =
	| 'ios_local_network_off'
	| 'macos_local_network_off'
	| 'android_local_network_off'
	| 'vpn_kill_switch'
	| 'firewall'
	| 'unknown';

/** What keeps this device off the local network, named only as far as the
 * error and the device's state tell. Android refuses with the same error for
 * its Local Network permission and its VPN lockdown, so there only the
 * permission names a cause. */
export function lanBlockedCause(
	blocked: LanBlocked,
	localNetworkPermissionGranted: boolean,
): LanBlockedCause {
	if (isAndroid) {
		return localNetworkPermissionGranted
			? 'unknown'
			: 'android_local_network_off';
	}
	switch (blocked.error) {
		case 'host_unreachable':
			// iOS user agents also say "like Mac OS X", so iOS goes first.
			if (isIos) return 'ios_local_network_off';
			if (isMac) return 'macos_local_network_off';
			return 'firewall';
		case 'network_unreachable':
			return blocked.tunnel_active ? 'vpn_kill_switch' : 'unknown';
		case 'permission_denied':
			return 'firewall';
	}
}

export const lanBlockedCauseDescriptions: Record<
	LanBlockedCause,
	() => string
> = {
	ios_local_network_off: m.connectionModeLanBlockedLocalNetworkOff,
	macos_local_network_off: m.connectionModeLanBlockedLocalNetworkOff,
	android_local_network_off: m.connectionModeLanBlockedLocalNetworkOff,
	vpn_kill_switch: m.connectionModeLanBlockedVpnKillSwitch,
	firewall: m.connectionModeLanBlockedFirewall,
	unknown: m.connectionModeLanBlocked,
};

/** Advice for the causes that have any; the rest keep the mode's own help. */
export const lanBlockedCauseHelp: Partial<
	Record<LanBlockedCause, () => string[]>
> = {
	ios_local_network_off: () => [
		m.connectionModeLanBlockedLocalNetworkOffProblem(),
		m.connectionModeLanBlockedIosHelp(),
	],
	macos_local_network_off: () => [
		m.connectionModeLanBlockedLocalNetworkOffProblem(),
		m.localHubLanBlockedMacosStep1(),
		m.localHubLanBlockedMacosStep2(),
		m.localHubLanBlockedMacosRecurs(),
	],
	android_local_network_off: () => [
		m.connectionModeLanBlockedLocalNetworkOffProblem(),
		m.connectionModeLanBlockedAndroidHelp(),
	],
	vpn_kill_switch: () => [m.connectionModeLanBlockedVpnKillSwitchHelp()],
	firewall: () => [m.connectionModeLanBlockedFirewallHelp()],
};

export const openLanBlockedCauseSettings: Partial<
	Record<LanBlockedCause, () => Promise<void>>
> = {
	ios_local_network_off: openAppSettings,
	android_local_network_off: openAppSettings,
	macos_local_network_off: openMacosLocalNetworkSettings,
};
