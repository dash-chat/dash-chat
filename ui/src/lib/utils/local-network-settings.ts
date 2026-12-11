import { openExternalUrl } from '$lib/utils/links';

// macOS 15 opens Privacy & Security here, one click short of Local Network.
const MACOS_LOCAL_NETWORK_SETTINGS_URL =
	'x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork';

export function openMacosLocalNetworkSettings(): Promise<void> {
	return openExternalUrl(MACOS_LOCAL_NETWORK_SETTINGS_URL);
}
