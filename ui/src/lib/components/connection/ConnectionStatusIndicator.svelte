<script lang="ts">
	import type {
		IOnlinePeersStore,
		MailboxTrackerStore,
		SettingsStore,
	} from 'dash-chat-stores';
	import {
		useReactivePromises,
		useReactiveValue,
	} from '$lib/stores/use-signal';
	import { getContext } from 'svelte';
	import { renderingResumedAt } from '$lib/stores/rendering-resumed.svelte';
	import {
		connectionModes,
		connectionStatus,
		UNKNOWN_CONNECTION_MODES,
		type ConnectionModes,
		type ConnectionStatus,
	} from './connection-status';
	import type { ConnectionStatusTag } from './connection-status-tags';
	import {
		lanBlockedCause,
		lanBlockedCauseDescriptions,
	} from './lan-blocked-cause';
	import { m } from '$lib/paraglide/messages.js';
	import { onActivate } from '$lib/utils/keyboard';
	import { isAndroid } from '$lib/utils/environment';
	import { localNetworkPermission } from '$lib/utils/local-network-permission';
	import ConnectionModeDialog from './ConnectionModeDialog.svelte';
	import ConnectionStatusIcon from './ConnectionStatusIcon.svelte';

	const mailboxTrackerStore: MailboxTrackerStore = getContext(
		'mailbox-tracker-store',
	);
	const onlinePeersStore: IOnlinePeersStore = getContext('online-peers-store');
	const settingsStore: SettingsStore = getContext('settings-store');
	const lanBlocked = useReactiveValue(settingsStore.lanBlocked);
	const wifiNetwork = useReactiveValue(settingsStore.wifiNetwork);

	let localNetworkPermissionGranted = $state(true);

	// Read when the block starts, not after: a permission granted mid-session
	// only takes effect once Dash Chat restarts, so its advice must stay.
	$effect(() => {
		if (!isAndroid || $lanBlocked === undefined || $lanBlocked === null) return;
		localNetworkPermission()
			.then(permission => {
				localNetworkPermissionGranted = permission === 'granted';
			})
			.catch(e => console.error('Failed to read local network permission:', e));
	});

	const currentLanBlockedCause = $derived(
		$lanBlocked === undefined || $lanBlocked === null
			? null
			: lanBlockedCause($lanBlocked, localNetworkPermissionGranted),
	);

	const inputs = useReactivePromises(() => [
		mailboxTrackerStore.connectionStatusForAllMailboxes(),
		onlinePeersStore.onlinePeersInAnyChat(),
	]);

	const ariaLabels: Record<ConnectionStatusTag, () => string> = {
		cloud: m.connectionStatusCloudAriaLabel,
		pending: m.connectionStatusPendingAriaLabel,
		local: m.connectionStatusLocalAriaLabel,
		p2p: m.connectionStatusP2pAriaLabel,
		disconnected: m.connectionStatusDisconnectedAriaLabel,
	};

	let dialogOpened = $state(false);

	/** While the internet carries messages, a blocked LAN costs nothing the
	 * user would notice, so only the dialog tells. */
	function badgedLanBlockedCause(modes: ConnectionModes) {
		return modes.internet === 'connected' ? null : currentLanBlockedCause;
	}

	function ariaLabel(status: ConnectionStatus, modes: ConnectionModes) {
		const label = ariaLabels[status.status]();
		const cause = badgedLanBlockedCause(modes);
		if (cause === null) return label;
		return `${label}. ${lanBlockedCauseDescriptions[cause]()}`;
	}
</script>

{#snippet chip(status: ConnectionStatus, modes: ConnectionModes)}
	<span
		data-testid="connection-status"
		data-status={status.status}
		class="flex cursor-pointer"
		role="button"
		tabindex={0}
		aria-label={ariaLabel(status, modes)}
		onclick={() => (dialogOpened = true)}
		onkeydown={onActivate(() => (dialogOpened = true))}
	>
		<span class="flex w-[35px] justify-center" aria-hidden="true">
			<ConnectionStatusIcon
				{status}
				withErrorBadge={badgedLanBlockedCause(modes) !== null}
			/>
		</span>
	</span>

	<ConnectionModeDialog
		bind:opened={dialogOpened}
		isolated={status.status === 'disconnected'}
		wifiNetwork={$wifiNetwork}
		{modes}
		lanBlockedCause={currentLanBlockedCause}
	/>
{/snippet}

{#await $inputs}
	{@render chip({ status: 'pending' }, UNKNOWN_CONNECTION_MODES)}
{:then [mailboxes, onlinePeers]}
	{@render chip(
		connectionStatus(
			mailboxes,
			onlinePeers.length > 0,
			renderingResumedAt.value,
		),
		connectionModes(mailboxes, onlinePeers.length, renderingResumedAt.value),
	)}
{:catch}
	<!-- A store that stalls rejects here, and can still resolve later. -->
	{@render chip({ status: 'pending' }, UNKNOWN_CONNECTION_MODES)}
{/await}
