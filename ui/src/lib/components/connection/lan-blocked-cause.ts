import { m } from '$lib/paraglide/messages.js';
import { isAndroid, isIos, isMac } from '$lib/utils/environment';
import { openMacosLocalNetworkSettings } from '$lib/utils/local-network-settings';
import { openAppSettings } from '@tauri-apps/plugin-barcode-scanner';
import type { LanBlocked } from 'dash-chat-stores';

export type LanBlockedCause =
	| 'ios_local_network_off'
	| 'macos_local_network_off'
	| 'android_local_network_blocked'
	| 'vpn_kill_switch'
	| 'firewall';

/** What most likely keeps this device off the local network, judged from the
 * error its multicast is refused with. Android's errors aren't mapped to their
 * causes yet, so every refusal there gets the same advice. */
export function lanBlockedCause(blocked: LanBlocked): LanBlockedCause {
	if (isAndroid) return 'android_local_network_blocked';
	switch (blocked) {
		case 'host_unreachable':
			// iOS user agents also say "like Mac OS X", so iOS goes first.
			if (isIos) return 'ios_local_network_off';
			if (isMac) return 'macos_local_network_off';
			return 'firewall';
		case 'network_unreachable':
			return 'vpn_kill_switch';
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
	android_local_network_blocked: m.connectionModeLanBlocked,
	vpn_kill_switch: m.connectionModeLanBlockedVpnKillSwitch,
	firewall: m.connectionModeLanBlockedFirewall,
};

export const lanBlockedCauseHelp: Record<LanBlockedCause, () => string[]> = {
	ios_local_network_off: () => [m.connectionModeLanBlockedIosHelp()],
	macos_local_network_off: () => [
		m.localHubLanBlockedMacosStep1(),
		m.localHubLanBlockedMacosStep2(),
		m.localHubLanBlockedMacosRecurs(),
	],
	android_local_network_blocked: () => [
		m.connectionModeLanBlockedAndroidHelp(),
		m.connectionModeLanBlockedAndroidVpnHelp(),
	],
	vpn_kill_switch: () => [m.connectionModeLanBlockedVpnKillSwitchHelp()],
	firewall: () => [m.connectionModeLanBlockedFirewallHelp()],
};

export const openLanBlockedCauseSettings: Partial<
	Record<LanBlockedCause, () => Promise<void>>
> = {
	ios_local_network_off: openAppSettings,
	android_local_network_blocked: openAppSettings,
	macos_local_network_off: openMacosLocalNetworkSettings,
};
