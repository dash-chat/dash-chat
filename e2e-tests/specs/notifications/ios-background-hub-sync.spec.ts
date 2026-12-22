import {
	type NotificationHelper,
	notificationHelperFor,
} from '../../helpers/components/notifications';
import { backToHome } from '../../helpers/flows/back-to-home';
import { createProfiles } from '../../helpers/flows/create-profiles';
import { exchangeContacts } from '../../helpers/flows/exchange-contacts';
import { SYNC_TIMEOUT } from '../../helpers/timeouts';
import {
	type LocalHub,
	spawnLocalHub,
	stopLocalHub,
} from '../../setup/local-hub';
import { isRemoteMailbox, killMailbox } from '../../setup/mailbox-control';
import { iosSavedSsid } from '../../setup/platforms/ios/wifi';
import { type Agent, setupAgents } from '../../setup/setup-agents';
import { iosHubSyncEnabled } from '../../setup/test-env';

/**
 * Messages reaching a closed app on an iPhone through a local hub alone: the
 * cloud mailbox is killed, so no push can announce them, and p2p is off, so
 * the hub is the only way from one agent to the other.
 *
 * Needs a physical iPhone on the host's Wi-Fi, and a build with the VPN
 * stand-in for the entitlement Apple has not granted yet. That build adds the
 * extension to the Xcode project in gen/apple: do not commit it.
 *
 *   E2E_IOS_HUB_SYNC=1 PHONES=ios just e2e run notifications/ios-background-hub-sync
 */
describe('Background hub sync (iPhone)', () => {
	let rex: Agent;
	let zoe: Agent;
	let hub: LocalHub | undefined;
	let notifications: NotificationHelper;

	before(async function () {
		if (!iosHubSyncEnabled() || isRemoteMailbox()) this.skip();
		[rex, zoe] = await setupAgents(this, [
			{ platform: 'ios' },
			{ platform: 'desktop' },
		]);
		notifications = notificationHelperFor(rex);
		await rex.disableP2p();
		await zoe.disableP2p();
		await createProfiles({ Rex: rex, Zoe: zoe });
		await exchangeContacts([rex, zoe]);
		await backToHome([rex, zoe]);

		await killMailbox();
		hub = await spawnLocalHub('background');
		for (const agent of [rex, zoe]) {
			await agent.homePage.connectionStatusIndicator.waitForStatus(
				'local',
				SYNC_TIMEOUT,
				'the agent never found the hub',
			);
		}
	});

	after(async () => {
		if (hub !== undefined) await stopLocalHub(hub);
	});

	it('is started from the offline settings, for the Wi-Fi the phone is on', async () => {
		const ssid = await iosSavedSsid(rex);
		await openOfflineSettings(rex);
		await rex.offlinePage.startHubSync(ssid);
		await rex.offlinePage.back.click();
		await rex.settingsPage.ready();
	});

	it('announces a message that reached the hub while the app was closed', async () => {
		await rex.stopApp();
		await zoe.homePage.chatListItem('Rex').click();
		await zoe.directChatPage.ready();
		const message = `hi HUB_${Date.now()}`;
		await zoe.directChatPage.composer.sendMessage(message);

		await expect(notifications).toHaveDelivered({
			title: 'Zoe',
			body: message,
		});

		await rex.startApp();
		await rex.homePage.ready();
		await rex.homePage.chatListItem('Zoe').click();
		await rex.directChatPage.ready();
		await rex.directChatPage.messages.waitForMessage(message);
	});

	it('leaves the app in working order next to it', async () => {
		const reply = `back ${Date.now()}`;
		await rex.directChatPage.composer.sendMessage(reply);
		await zoe.directChatPage.messages.waitForMessage(reply);

		const live = `live ${Date.now()}`;
		await zoe.directChatPage.composer.sendMessage(live);
		await rex.directChatPage.messages.waitForMessage(live);
	});

	it('is turned off from the same place', async () => {
		await rex.directChatPage.back.click();
		await rex.homePage.ready();
		await openOfflineSettings(rex);
		await rex.offlinePage.stopHubSync();
	});
});

async function openOfflineSettings(agent: Agent): Promise<void> {
	await agent.mainTabbar.settingsTab.click();
	await agent.settingsPage.ready();
	await agent.settingsPage.offlineLink.click();
	await agent.offlinePage.ready();
}
