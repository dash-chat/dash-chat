<script lang="ts">
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { getContext } from 'svelte';
	import {
		type ContactsStore,
		type Error,
		type SettingsStore,
		invokeAfterSetup,
	} from 'dash-chat-stores';
	import AvatarPicker from './AvatarPicker.svelte';
	import { m } from '$lib/paraglide/messages.js';
	import { showToast } from '$lib/utils/toasts';
	import { isAndroid, isMobile } from '$lib/utils/environment';
	import {
		Page,
		Button,
		ListInput,
		List,
		useTheme,
		Navbar,
		NavbarBackLink,
		Card,
	} from 'konsta/svelte';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import FixedActionButton from '$lib/components/FixedActionButton.svelte';
	import ReverseScrollPage from '$lib/components/ReverseScrollPage.svelte';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { ensureNotificationPermission } from '$lib/utils/notifications';
	import { localNetworkPermission } from '$lib/utils/local-network-permission';
	import { mdiCamera, mdiAccount } from '@mdi/js';
	import Avatar from './Avatar.svelte';

	const contactsStore: ContactsStore = getContext('contacts-store');
	const settingsStore: SettingsStore = getContext('settings-store');
	let name = $state<string | undefined>(undefined);
	let surname = $state<string | undefined>(undefined);
	let avatar = $state<string | undefined>(undefined);
	let showPicker = $state(false);
	let pickerAvatar = $state<string | undefined>(undefined);

	function openPicker() {
		pickerAvatar = avatar;
		showPicker = true;
	}

	function closePicker() {
		showPicker = false;
	}

	function selectAvatar() {
		avatar = pickerAvatar;
		showPicker = false;
	}

	async function requestLocalNetworkPermission() {
		if (!isAndroid) return;
		try {
			if ((await localNetworkPermission()) !== 'granted') {
				await invokeAfterSetup('plugin:network-interfaces|request_permissions');
			}
		} catch (e) {
			console.error('Failed to request local network permission:', e);
		}
	}

	async function enableNotifications() {
		if (!isMobile) return;
		try {
			if (await ensureNotificationPermission()) {
				await settingsStore.setNotificationsEnabled(true);
			}
		} catch (e) {
			console.error('Failed to setup push notifications:', e);
		}
	}

	async function setProfile() {
		try {
			await contactsStore.client.setProfile({
				name: name!,
				surname,
				avatar,
				about: undefined,
			});
			await requestLocalNetworkPermission();
			await enableNotifications();
		} catch (e) {
			console.error(e);
			const error = e as Error;
			switch (error.kind) {
				case 'AuthorOperation':
					showToast(m.errorSetProfile(), 'error');
					break;
				default:
					showToast(m.errorUnexpected(), 'unexpected', e);
			}
		}
	}
	const theme = $derived(useTheme());
	const pickerHasChanges = $derived(pickerAvatar !== avatar);

	const avatarSize = 100;

	const NAME_INPUT_ID = 'create-profile-name-input';

	// Focus name input when rendering the page
	$effect(() => {
		document.getElementById(NAME_INPUT_ID)?.focus();
	});
</script>

{#if showPicker}
	<Page class="pb-keyboard-safe">
		<AvatarPicker
			bind:avatar={pickerAvatar}
			onClose={closePicker}
			onSave={selectAvatar}
			saveLabel={m.save()}
			saveDisabled={!pickerHasChanges}
		/>
	</Page>
{:else}
	<!-- ReverseScrollPage fills its parent, which the mobile shell sizes for the
	     chats; onboarding is outside that shell. -->
	<div class="relative h-[calc(100vh-var(--keyboard-safe-bottom))]">
		<ReverseScrollPage>
			{#snippet navbar()}
				<Navbar title={m.setProfile()} titleClass="opacity1" transparent={true}>
					{#snippet left()}
						<NavbarBackLink
							onClick={() => history.back()}
							data-testid="create-profile-back"
						/>
					{/snippet}

					{#snippet subtitle()}{/snippet}
				</Navbar>
			{/snippet}

			<div class="column">
				<div
					class="center-in-desktop column gap-2 p-2 {isMobile
						? 'pb-20'
						: 'pb-24'}"
				>
					<span
						class="quiet px-4 text-center text-balance"
						class:py-2={!isMobile}
						class:pt-4={theme === 'ios'}
					>
						{m.setProfileExplanation()}
					</span>

					<button
						type="button"
						class="avatar-btn"
						style="height: {avatarSize}px; position: relative; align-self: center; cursor: pointer"
						onclick={openPicker}
					>
						{#if avatar}
							<Avatar image={avatar} alt="Avatar" size={avatarSize} />
						{:else}
							<Button
								rounded
								style="border-radius: 50%; height: {avatarSize}px; width: {avatarSize}px"
							>
								<wa-icon
									src={wrapPathInSvg(mdiAccount)}
									label={m.addAvatarImage()}
									style="font-size: {avatarSize * 0.6}px;"
								></wa-icon>
							</Button>
						{/if}
						<Card
							class="icon-only-card"
							raised
							style="position: absolute; pointer-events: none; bottom: 0px; inset-inline-end: -6px; z-index: 10;"
						>
							<wa-icon src={wrapPathInSvg(mdiCamera)}></wa-icon>
						</Card>
					</button>

					<List
						inset={isWideScreen.value || theme === 'ios'}
						strongIos
						class={isMobile ? '!my-0' : ''}
					>
						<ListInput
							type="text"
							value={name ?? ''}
							onInput={e => (name = e.target.value)}
							placeholder={m.nameRequired()}
							inputId={NAME_INPUT_ID}
							data-testid="create-profile-name"
						></ListInput>
						<ListInput
							type="text"
							value={surname ?? ''}
							onInput={e => (surname = e.target.value)}
							placeholder={m.surnameOptional()}
							data-testid="create-profile-surname"
						></ListInput>
					</List>
				</div>
			</div>
		</ReverseScrollPage>
	</div>

	<FixedActionButton
		wide
		onClick={setProfile}
		disabled={name === undefined || name === ''}
		testId="create-profile-create-btn"
	>
		{m.create()}
	</FixedActionButton>
{/if}

<style>
	.avatar-btn {
		background: transparent;
		border: none;
		padding: 0;
	}
</style>
