<script lang="ts">
	import internetConnectedSvg from '$lib/assets/connection-mode/internet-connected.svg?raw';
	import internetFailedSvg from '$lib/assets/connection-mode/internet-failed.svg?raw';
	import internetSearchingSvg from '$lib/assets/connection-mode/internet-searching.svg?raw';
	import localHubCenteredSvg from '$lib/assets/connection-mode/local-hub-centered.svg?raw';
	import localHubFailedSvg from '$lib/assets/connection-mode/local-hub-failed.svg?raw';
	import localHubConnectedSvg from '$lib/assets/connection-mode/local-hub-connected.svg?raw';
	import localHubNotFoundSvg from '$lib/assets/connection-mode/local-hub-not-found.svg?raw';
	import phoneToPhoneCenteredSvg from '$lib/assets/connection-mode/phone-to-phone-centered.svg?raw';
	import phoneToPhoneFailedSvg from '$lib/assets/connection-mode/phone-to-phone-failed.svg?raw';
	import phoneToPhoneConnectedSvg from '$lib/assets/connection-mode/phone-to-phone-connected.svg?raw';
	import phoneToPhoneNotFoundSvg from '$lib/assets/connection-mode/phone-to-phone-not-found.svg?raw';
	import isolationSvg from '$lib/assets/connection-mode/isolation.svg?raw';
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import Modal from '$lib/components/Modal.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { mdiArrowLeft } from '@mdi/js';
	import { Button, Dialog, Link, List, ListItem } from 'konsta/svelte';
	import { showToast } from '$lib/utils/toasts';
	import {
		isWifiWithoutInternet,
		type ConnectionModes,
		type InternetStatus,
	} from './connection-status';
	import type { ConnectionModeStatus } from './connection-status-tags';
	import type { WifiNetwork } from 'tauri-plugin-wifi-api';
	import {
		lanBlockedCauseDescriptions,
		lanBlockedCauseHelp,
		openLanBlockedCauseSettings,
		type LanBlockedCause,
	} from './lan-blocked-cause';

	let {
		opened = $bindable(false),
		isolated,
		wifiNetwork,
		modes,
		lanBlockedCause,
	}: {
		opened: boolean;
		isolated: boolean;
		wifiNetwork: WifiNetwork | undefined;
		modes: ConnectionModes;
		lanBlockedCause: LanBlockedCause | null;
	} = $props();

	const internetModeStatuses: Record<InternetStatus, ConnectionModeStatus> = {
		connected: 'connected',
		pending: 'searching',
		disconnected: 'failed',
	};
	const internetIcons: Record<InternetStatus, string> = {
		connected: internetConnectedSvg,
		pending: internetSearchingSvg,
		disconnected: internetFailedSvg,
	};
	const internetDescriptions: Record<InternetStatus, () => string> = {
		connected: m.connectionModeConnected,
		pending: m.connectionModeTryingToConnect,
		disconnected: m.connectionModeInternetNoAccess,
	};

	// Konsta renders snippet titles, but types the props as strings.
	type DialogTitle = InstanceType<typeof Dialog>['$$prop_def']['title'];
	type ListItemTitle = InstanceType<typeof ListItem>['$$prop_def']['title'];

	type ModeWithHelp = 'wifi-without-internet' | 'local-hub' | 'phone-to-phone';
	interface ModeWithHelpView {
		status: ConnectionModeStatus | undefined;
		icon: string;
		/** The list's icons leave room for a status badge; the help view's
		 * circle needs the glyph in the middle. */
		helpIcon: string;
		title: string;
		description: string | undefined;
		help: string[];
		openSettings: (() => Promise<void>) | undefined;
	}

	let helpFor: ModeWithHelp | undefined = $state();

	$effect(() => {
		if (opened) helpFor = undefined;
	});

	function lanModeStatus(connected: boolean): ConnectionModeStatus {
		if (connected) return 'connected';
		return lanBlockedCause === null ? 'searching' : 'failed';
	}

	function failedCause(status: ConnectionModeStatus): LanBlockedCause | null {
		return status === 'failed' ? lanBlockedCause : null;
	}

	function lanBlockedHelp(cause: LanBlockedCause | null): string[] | undefined {
		return cause === null ? undefined : lanBlockedCauseHelp[cause]?.();
	}

	const localHubStatus = $derived(
		lanModeStatus(modes.reachableLocalHubsCount > 0),
	);
	const phoneToPhoneStatus = $derived(
		lanModeStatus(modes.onlinePeersCount > 0),
	);
	const localHubFailedCause = $derived(failedCause(localHubStatus));
	const phoneToPhoneFailedCause = $derived(failedCause(phoneToPhoneStatus));

	const wifiWithoutInternet = $derived(
		isWifiWithoutInternet(isolated, wifiNetwork, lanBlockedCause !== null),
	);

	const modesWithHelp: Record<ModeWithHelp, ModeWithHelpView> = $derived({
		'wifi-without-internet': {
			status: undefined,
			icon: isolationSvg,
			helpIcon: isolationSvg,
			title: m.connectionModeWifiWithoutInternetTitle(),
			description: undefined,
			help: [m.connectionModeWifiWithoutInternetHelp()],
			openSettings: undefined,
		},
		'local-hub': {
			status: localHubStatus,
			icon: {
				connected: localHubConnectedSvg,
				searching: localHubNotFoundSvg,
				failed: localHubFailedSvg,
			}[localHubStatus],
			helpIcon: localHubCenteredSvg,
			title: m.connectionModeLocalHubTitle(),
			description:
				localHubFailedCause !== null
					? lanBlockedCauseDescriptions[localHubFailedCause]()
					: localHubStatus === 'connected'
						? m.connectionModeLocalHubConnected({
								count: modes.reachableLocalHubsCount,
							})
						: m.connectionModeLocalHubNotFound(),
			help: lanBlockedHelp(localHubFailedCause) ?? [
				m.connectionModeLocalHubHelp(),
				m.connectionModeLocalHubWifiOff(),
			],
			openSettings:
				localHubFailedCause !== null
					? openLanBlockedCauseSettings[localHubFailedCause]
					: undefined,
		},
		'phone-to-phone': {
			status: phoneToPhoneStatus,
			icon: {
				connected: phoneToPhoneConnectedSvg,
				searching: phoneToPhoneNotFoundSvg,
				failed: phoneToPhoneFailedSvg,
			}[phoneToPhoneStatus],
			helpIcon: phoneToPhoneCenteredSvg,
			title: m.connectionModePhoneToPhoneTitle(),
			description:
				phoneToPhoneFailedCause !== null
					? lanBlockedCauseDescriptions[phoneToPhoneFailedCause]()
					: phoneToPhoneStatus === 'connected'
						? m.connectionModePhoneToPhoneFound({
								count: modes.onlinePeersCount,
							})
						: m.connectionModePhoneToPhoneNotFound(),
			help: lanBlockedHelp(phoneToPhoneFailedCause) ?? [
				m.connectionModePhoneToPhoneHelp(),
				m.connectionModePhoneToPhoneWifiOff(),
			],
			openSettings:
				phoneToPhoneFailedCause !== null
					? openLanBlockedCauseSettings[phoneToPhoneFailedCause]
					: undefined,
		},
	});

	const helpOpenSettings = $derived(
		helpFor === undefined ? undefined : modesWithHelp[helpFor].openSettings,
	);

	async function openSettings(open: () => Promise<void>) {
		try {
			await open();
		} catch (e) {
			showToast(m.errorUnexpected(), 'unexpected', e);
		}
	}

	function closeOnEscape(event: KeyboardEvent) {
		if (opened && event.key === 'Escape') opened = false;
	}
</script>

<svelte:window onkeydown={closeOnEscape} />

{#snippet modeIcon(icon: string, sizeClass = 'size-11')}
	<span class="block shrink-0 {sizeClass} *:size-full" aria-hidden="true">
		{@html icon}
	</span>
{/snippet}

{#snippet mode(
	id: string,
	status: ConnectionModeStatus | undefined,
	icon: string,
	name: string,
	description: string | undefined,
	onClick?: () => void,
)}
	<!-- Both lines go in the title: Konsta centres its chevron on the title,
	     and would leave it level with the first line of a subtitled item. -->
	{#snippet nameAndDescription()}
		<div>{name}</div>
		{#if description !== undefined}
			<div class="text-sm opacity-70">{description}</div>
		{/if}
	{/snippet}
	<ListItem
		link={onClick !== undefined}
		mediaClass="me-1!"
		title={nameAndDescription as ListItemTitle}
		{onClick}
		data-testid="connection-mode-{id}"
		data-status={status}
	>
		{#snippet media()}
			{@render modeIcon(icon)}
		{/snippet}
	</ListItem>
{/snippet}

{#snippet modeWithHelp(id: ModeWithHelp)}
	{@const view = modesWithHelp[id]}
	{@render mode(
		id,
		view.status,
		view.icon,
		view.title,
		view.description,
		() => (helpFor = id),
	)}
{/snippet}

{#snippet helpTitle()}
	{#if helpFor !== undefined}
		<span class="flex flex-col items-start gap-4">
			<!-- Konsta pads an icon link by 12px, which would indent the arrow. -->
			<Link
				iconOnly
				class="-ms-3"
				aria-label={m.connectionModeHelpBack()}
				data-testid="connection-mode-help-back"
				onClick={() => (helpFor = undefined)}
			>
				<wa-icon class="rtl:-scale-x-100" src={wrapPathInSvg(mdiArrowLeft)}
				></wa-icon>
			</Link>
			<span class="flex items-center gap-2">
				{@render modeIcon(
					modesWithHelp[helpFor].helpIcon,
					'size-11 rounded-full bg-black/5 dark:bg-white/10',
				)}
				{modesWithHelp[helpFor].title}
			</span>
		</span>
	{/if}
{/snippet}

<Modal bind:opened>
	{#snippet children(modal)}
		<!-- Wide enough for the longest status to stay on one line. -->
		<Dialog
			class="w-[calc(100vw-2rem)]! max-w-96!"
			data-testid="connection-status-dialog"
			opened={modal.opened}
			onBackdropClick={modal.close}
			title={helpFor === undefined
				? m.connectionModeTitle()
				: (helpTitle as DialogTitle)}
		>
			{#if helpFor !== undefined}
				<div
					class="flex flex-col gap-4"
					data-testid="connection-mode-{helpFor}-help"
				>
					{#each modesWithHelp[helpFor].help as paragraph}
						<p class="text-wrap">{paragraph}</p>
					{/each}
					{#if helpOpenSettings !== undefined}
						{@const open = helpOpenSettings}
						<Button
							rounded
							tonal
							onClick={() => openSettings(open)}
							data-testid="connection-mode-open-settings"
						>
							{m.settings()}
						</Button>
					{/if}
				</div>
			{:else}
				<!-- Bleeds into the dialog's padding by the items' own inset, so
				     their content lines up with the title and the press highlight
				     reaches past the chevron. -->
				<List nested dividers={false} class="-mx-4">
					{#if wifiWithoutInternet}
						{@render modeWithHelp('wifi-without-internet')}
					{:else if isolated}
						{@render mode(
							'isolation',
							undefined,
							isolationSvg,
							m.connectionModeIsolationTitle(),
							m.connectionModeIsolationDescription(),
						)}
					{/if}
					{@render mode(
						'internet',
						internetModeStatuses[modes.internet],
						internetIcons[modes.internet],
						m.connectionModeInternetTitle(),
						internetDescriptions[modes.internet](),
					)}
					{@render modeWithHelp('local-hub')}
					{@render modeWithHelp('phone-to-phone')}
				</List>
			{/if}
		</Dialog>
	{/snippet}
</Modal>
