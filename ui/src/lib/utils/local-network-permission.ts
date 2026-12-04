import { invokeAfterSetup } from 'dash-chat-stores';

type PermissionState =
	| 'granted'
	| 'denied'
	| 'prompt'
	| 'prompt-with-rationale';

/** Android's Local Network permission, which reads as granted on versions
 * that don't have it. */
export async function localNetworkPermission(): Promise<PermissionState> {
	const { localNetwork } = await invokeAfterSetup<{
		localNetwork: PermissionState;
	}>('plugin:network-interfaces|check_permissions');
	return localNetwork;
}
