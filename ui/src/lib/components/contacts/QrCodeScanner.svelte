<script lang="ts">
	import { getContext, onMount, onDestroy } from 'svelte';
	import type { AddContactError, ContactsStore } from 'dash-chat-stores';
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { Button, Dialog, DialogButton } from 'konsta/svelte';
	import {
		checkPermissions,
		openAppSettings,
	} from '@tauri-apps/plugin-barcode-scanner';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { mdiImageSearchOutline } from '@mdi/js';
	import { m } from '$lib/paraglide/messages.js';
	import { requestCameraPermission, scanQrCode } from '$lib/utils/qrcode';
	import { showToast } from '$lib/utils/toasts';
	import { isIos, isTauriEnv } from '$lib/utils/environment';
	import {
		addContactErrorMessage,
		addContactFromLink,
	} from '$lib/deep-links/add-contact';
	import PermissionSettingsSheet from '$lib/components/PermissionSettingsSheet.svelte';
	import QrCodeUploader from './QrCodeUploader.svelte';

	type SelectImageHandler = (code: string) => void | Promise<void>;

	let {
		onSelectImage,
	}: {
		onSelectImage: SelectImageHandler;
	} = $props();

	const contactsStore: ContactsStore = getContext('contacts-store');

	let uploaderRef: QrCodeUploader | null = $state(null);
	let cameraAllowed = $state<boolean | undefined>(undefined);
	let requestingCamera = $state(false);
	let scanFailed = $state(false);
	let scanError = $state({ title: '', message: '' });
	let scanErrorOpen = $state(false);
	let showSettingsSheet = $state(false);

	let cancelled = false;
	let scanning = false;

	export async function cancelScanner() {
		if (cancelled) return;
		cancelled = true;

		if (isTauriEnv()) {
			const { cancel } = await import('@tauri-apps/plugin-barcode-scanner');
			await cancel();
		}
	}

	onMount(() => {
		cancelled = false;
		startIfAllowed();
		document.addEventListener('visibilitychange', startIfAllowed);
	});

	onDestroy(() => {
		document.removeEventListener('visibilitychange', startIfAllowed);
		// Fire and forget, we don't want to await this and block the UI from closing
		cancelScanner();
	});

	/** Also run on coming back from the system settings, where the camera may
	 * have just been allowed. */
	async function startIfAllowed() {
		if (cameraAllowed === true || document.visibilityState !== 'visible')
			return;
		try {
			if ((await checkPermissions()) === 'granted') startScanning();
			else if (!scanning) cameraAllowed = false;
		} catch (e) {
			console.error(e);
			showToast(m.errorScanningQrCode(), 'error');
		}
	}

	async function allowCamera() {
		requestingCamera = true;
		try {
			// The OS stops showing its prompt once the camera is denied for good,
			// which is the only time the plugin reports 'denied'.
			if (
				(await checkPermissions()) !== 'denied' &&
				(await requestCameraPermission())
			) {
				startScanning();
			} else if ((await checkPermissions()) === 'denied') {
				askToAllowInSettings();
			} else {
				showToast(m.scanQrCameraPermissionDenied());
			}
		} catch (e) {
			console.error(e);
			showToast(m.errorScanningQrCode(), 'error');
		} finally {
			requestingCamera = false;
		}
	}

	function askToAllowInSettings() {
		if (isIos) openSettings();
		else showSettingsSheet = true;
	}

	async function openSettings() {
		try {
			await openAppSettings();
		} catch (e) {
			console.error('Failed to open app settings', e);
			showToast(m.errorUnexpected(), 'unexpected', e);
		}
	}

	/** A no-op once scanning or after leaving the tab, as the permission it
	 * waits on can settle late or twice. */
	function startScanning() {
		if (cancelled || scanning) return;
		scanning = true;
		cameraAllowed = true;
		scan();
	}

	async function scan() {
		let link: string;
		try {
			link = await scanQrCode();
		} catch (e) {
			if (cancelled) return;
			console.error(e);
			scanFailed = true;
			return;
		}
		try {
			await addContactFromLink(contactsStore, link);
		} catch (e) {
			console.error(e);
			showScanError(e as AddContactError);
		}
	}

	function showScanError(error: AddContactError) {
		const message = addContactErrorMessage(error);
		if (message === undefined)
			showToast(m.errorUnexpected(), 'unexpected', error);
		scanError = {
			title:
				error.kind === 'InvalidContactCode'
					? m.scanQrInvalidCodeTitle()
					: m.scanQrAddContactFailedTitle(),
			message: message ?? m.errorAddContact(),
		};
		scanErrorOpen = true;
	}

	function closeScanError() {
		scanErrorOpen = false;
		scan();
	}

	function retryScan() {
		scanFailed = false;
		scan();
	}
</script>

<div class="column" style="position: relative; flex: 1;">
	<div
		class="fixed bottom-0 inset-x-0 bg-black/50 pointer-events-none"
		style="height: env(safe-area-inset-bottom, 0px)"
	></div>
	<div
		class="row p-4"
		style="color: white; align-items: center; justify-content: center; z-index: 1; text-align: center"
	>
		<span class="w-60">{m.scanQrCodeOfYourContact()}</span>
	</div>
	{#if cameraAllowed === false}
		<div class="fixed inset-0 z-0 bg-black pointer-events-none"></div>
		<div
			class="z-[1] flex flex-1 flex-col items-center justify-center gap-4 px-8 text-center"
		>
			<span class="text-white">{m.scanQrCameraPermissionPrompt()}</span>
			<Button
				rounded
				tonal
				class="w-auto"
				disabled={requestingCamera}
				onClick={allowCamera}
				data-testid="qr-scanner-allow-camera"
			>
				{m.scanQrAllowCameraAccess()}
			</Button>
		</div>
	{:else if scanFailed}
		<div class="fixed inset-0 z-0 bg-black pointer-events-none"></div>
		<div
			class="z-[1] flex flex-1 flex-col items-center justify-center gap-4 px-8 text-center"
		>
			<span class="text-white">{m.errorScanningQrCode()}</span>
			<Button
				rounded
				tonal
				class="w-auto"
				onClick={retryScan}
				data-testid="qr-scanner-retry"
			>
				{m.retry()}
			</Button>
		</div>
	{:else}
		<div
			class="column"
			style="flex: 1; align-items: center; justify-content: center"
		>
			<div class="barcode-scanner--area--container">
				<div class="square surround-cover">
					<div class="barcode-scanner--area--outer surround-cover"></div>
				</div>
			</div>
		</div>
	{/if}
	<div
		style="padding-bottom: 24px; padding-top: 24px; display: flex; justify-content: center; z-index: 1;"
	>
		<button
			class="w-14 h-14 rounded-full bg-white text-gray-700 border-none cursor-pointer flex items-center justify-center shadow-[0_2px_8px_rgba(0,0,0,0.3)] transition-transform duration-200 hover:scale-105 active:scale-95"
			onclick={() => uploaderRef?.trigger()}
			aria-label={m.photo()}
			data-testid="add-contact-select-image-btn"
		>
			<wa-icon
				src={wrapPathInSvg(mdiImageSearchOutline)}
				style="font-size: 28px"
			></wa-icon>
		</button>
	</div>

	<QrCodeUploader {onSelectImage} bind:this={uploaderRef} />
</div>

<Dialog
	opened={scanErrorOpen}
	onBackdropClick={closeScanError}
	title={scanError.title}
>
	<span data-testid="qr-scan-error">{scanError.message}</span>
	{#snippet buttons()}
		<DialogButton onClick={closeScanError}>{m.ok()}</DialogButton>
	{/snippet}
</Dialog>

<PermissionSettingsSheet
	bind:opened={showSettingsSheet}
	title={m.scanQrCameraSettingsTitle()}
	subtitle={m.scanQrCameraSettingsSubtitle()}
	steps={[
		m.scanQrCameraSettingsStep1(),
		m.scanQrCameraSettingsStep2(),
		m.scanQrCameraSettingsStep3(),
	]}
/>

<style>
	.square {
		width: 100%;
		position: relative;
		overflow: hidden;
		transition: 0.3s;
	}
	.square:after {
		content: '';
		top: 0;
		display: block;
		padding-bottom: 100%;
	}
	.square > div {
		position: absolute;
		inset: 0;
	}

	.surround-cover {
		box-shadow: 0 0 0 99999px rgba(0, 0, 0, 0.5);
	}

	.barcode-scanner--area--container {
		width: 80%;
		max-width: min(500px, 80vh);
	}
	.barcode-scanner--area--outer {
		display: flex;
		border-radius: 1em;
	}
</style>
