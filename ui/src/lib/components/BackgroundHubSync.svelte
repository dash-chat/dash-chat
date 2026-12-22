<script lang="ts">
	import { getContext } from 'svelte';
	import {
		BlockFooter,
		BlockTitle,
		List,
		ListInput,
		ListItem,
		Toggle,
		useTheme,
	} from 'konsta/svelte';
	import type { BackgroundHubSync, SettingsStore } from 'dash-chat-stores';
	import { m } from '$lib/paraglide/messages.js';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import { showToast } from '$lib/utils/toasts';

	const theme = $derived(useTheme());
	const settingsStore: SettingsStore = getContext('settings-store');

	let sync = $state<BackgroundHubSync | null>(null);
	let network = $state('');
	let toggling = $state(false);
	const enabled = $derived(!!sync?.network);

	settingsStore.client
		.backgroundHubSync()
		.then(current => {
			sync = current;
			network = current?.network ?? '';
		})
		.catch(e => showToast(m.errorUnexpected(), 'unexpected', e));

	async function toggle() {
		toggling = true;
		const wanted = enabled ? null : network.trim();
		try {
			await settingsStore.client.setBackgroundHubSyncNetwork(wanted);
			sync = { network: wanted };
		} catch (e) {
			showToast(m.errorUnexpected(), 'unexpected', e);
		} finally {
			toggling = false;
		}
	}
</script>

{#if sync}
	<div class="column center-in-desktop">
		<BlockTitle>{m.backgroundHubSync()}</BlockTitle>
		<List strongIos inset={isWideScreen.value || theme === 'ios'}>
			<ListInput
				type="text"
				label={m.backgroundHubSyncNetwork()}
				placeholder={m.backgroundHubSyncNetworkPlaceholder()}
				bind:value={network}
				disabled={enabled || toggling}
				autocapitalize="off"
				autocomplete="off"
				spellcheck="false"
				data-testid="offline-hub-sync-network"
			/>
			<ListItem
				title={m.startBackgroundHubSync()}
				data-testid="offline-hub-sync-toggle"
			>
				{#snippet after()}
					<Toggle
						checked={enabled}
						disabled={toggling || network.trim() === ''}
						onChange={toggle}
					/>
				{/snippet}
			</ListItem>
		</List>
		<BlockFooter class="px-4">{m.backgroundHubSyncDescription()}</BlockFooter>
	</div>
{/if}
