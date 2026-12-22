import { tid } from '../../selectors';
import { TestHelper } from '../test-helper';

const TOGGLE_INPUT_SELECTOR = `${tid('offline-local-mailbox-toggle')} input[type="checkbox"]`;
const HUB_SYNC_NETWORK_INPUT_SELECTOR = `${tid('offline-hub-sync-network')} input`;
const HUB_SYNC_TOGGLE_INPUT_SELECTOR = `${tid('offline-hub-sync-toggle')} input[type="checkbox"]`;
const BACKGROUND_MODE_TOGGLE_INPUT_SELECTOR = `${tid('offline-background-mode-toggle')} input[type="checkbox"]`;

export class OfflinePage extends TestHelper {
	back = this.el(tid('offline-back'));
	localMailboxToggle = this.el(tid('offline-local-mailbox-toggle'));
	toggleInput = this.el(TOGGLE_INPUT_SELECTOR);
	backgroundModeToggle = this.el(tid('offline-background-mode-toggle'));
	backgroundModeToggleInput = this.el(BACKGROUND_MODE_TOGGLE_INPUT_SELECTOR);
	hubSyncNetwork = this.el(HUB_SYNC_NETWORK_INPUT_SELECTOR);
	hubSyncToggle = this.el(tid('offline-hub-sync-toggle'));
	localMailboxLanBlocked = this.el(tid('offline-local-mailbox-lan-blocked'));
	openLocalNetworkSettings = this.el(
		tid('offline-local-mailbox-open-settings'),
	);

	async ready() {
		// Desktop shows the local-mailbox toggle, Android only the
		// background-mode one, an iPhone only the hub-sync one, in builds that
		// have it; wait for whichever this platform renders.
		await this.agent.waitUntil(
			async () =>
				(await this.localMailboxToggle.isExisting()) ||
				(await this.backgroundModeToggle.isExisting()) ||
				(await this.hubSyncToggle.isExisting()),
		);
	}

	private async toggleChecked(): Promise<boolean> {
		return this.agent.execute(
			(sel: string) =>
				(document.querySelector(sel) as HTMLInputElement | null)?.checked ??
				false,
			TOGGLE_INPUT_SELECTOR,
		);
	}

	private async checkedFor(sel: string): Promise<boolean> {
		return this.agent.execute(
			(s: string) =>
				(document.querySelector(s) as HTMLInputElement | null)?.checked ??
				false,
			sel,
		);
	}

	/** Toggle the local mailbox switch. Assumes the agent is on /settings/offline. */
	async setLocalMailboxEnabled(enabled: boolean): Promise<void> {
		await this.toggleInput.waitForExist();
		if ((await this.toggleChecked()) === enabled) return;
		// The checkbox has `sr-only` styling (visually hidden), which trips
		// WebDriver's interactability check. Dispatch the click in-page instead.
		await this.agent.execute((sel: string) => {
			(document.querySelector(sel) as HTMLInputElement | null)?.click();
		}, TOGGLE_INPUT_SELECTOR);
		await this.agent.waitUntil(
			async () => (await this.toggleChecked()) === enabled,
		);
	}

	/**
	 * Toggle the Android background mode switch. Assumes the agent is on
	 * /settings/offline and running on Android (the toggle only renders there).
	 */
	async setBackgroundModeEnabled(enabled: boolean): Promise<void> {
		await this.backgroundModeToggleInput.waitForExist();
		if (
			(await this.checkedFor(BACKGROUND_MODE_TOGGLE_INPUT_SELECTOR)) === enabled
		)
			return;
		await this.agent.execute((sel: string) => {
			(document.querySelector(sel) as HTMLInputElement | null)?.click();
		}, BACKGROUND_MODE_TOGGLE_INPUT_SELECTOR);
		await this.agent.waitUntil(
			async () =>
				(await this.checkedFor(BACKGROUND_MODE_TOGGLE_INPUT_SELECTOR)) ===
				enabled,
		);
	}

	/** Sync with hubs in the background on `ssid`, allowing the VPN
	 *  configuration iOS asks about. */
	async startHubSync(ssid: string): Promise<void> {
		// The session's alert monitor would answer with "Don't Allow".
		await this.agent.updateSettings({
			acceptAlertButtonSelector:
				'**/XCUIElementTypeButton[`label == "Allow" OR label == "Permitir"`]',
		});
		await this.typeInto(HUB_SYNC_NETWORK_INPUT_SELECTOR, ssid);
		await this.toggleHubSync(true);
	}

	stopHubSync(): Promise<void> {
		return this.toggleHubSync(false);
	}

	private async toggleHubSync(enabled: boolean): Promise<void> {
		await this.agent.execute((sel: string) => {
			(document.querySelector(sel) as HTMLInputElement | null)?.click();
		}, HUB_SYNC_TOGGLE_INPUT_SELECTOR);
		// The click flips the switch by itself. The app is done once the switch
		// is usable again; the network is locked only while the sync is on.
		await this.agent.waitUntil(() =>
			this.agent.execute(
				(toggle: string, network: string, enabled: boolean) => {
					const isDisabled = (sel: string) =>
						(document.querySelector(sel) as HTMLInputElement | null)?.disabled;
					return (
						isDisabled(toggle) === false && isDisabled(network) === enabled
					);
				},
				HUB_SYNC_TOGGLE_INPUT_SELECTOR,
				HUB_SYNC_NETWORK_INPUT_SELECTOR,
				enabled,
			),
		);
	}
}
