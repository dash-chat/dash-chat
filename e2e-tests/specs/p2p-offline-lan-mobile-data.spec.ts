/**
 * Two contacts on a Wi-Fi with no internet, first without mobile data, then
 * with it on one phone. Android then keeps the cellular network as its
 * default, since the Wi-Fi fails validation, and a socket bound to no network
 * follows the default. The cloud mailbox is down, so only a direct connection
 * over the Wi-Fi can carry their messages.
 *
 * Needs two android phones, one of them with a SIM that has mobile data, and
 * a network in E2E_WIFI_NETWORKS other than the one the phones are on; skips
 * otherwise:
 *   PHONES=android,android just e2e run p2p-offline-lan-mobile-data
 */
import { createProfiles } from '../helpers/flows/create-profiles';
import { exchangeContacts } from '../helpers/flows/exchange-contacts';
import { isRemoteMailbox, killMailbox } from '../setup/mailbox-control';
import { type Agent, setupAgents } from '../setup/setup-agents';
import { type WifiNetwork, wifiNetworks } from '../setup/test-env';

/** How long the cellular network gets to reach the internet once mobile data
 *  is on. */
const MOBILE_DATA_UP_MS = 30_000;

async function joinOfflineWifi(
	agent: Agent,
	network: WifiNetwork,
): Promise<void> {
	await agent.joinWifi(network.ssid, network.passphrase);
	if (await agent.hasInternet()) {
		throw new Error(
			`"${network.ssid}" reaches the internet; this spec needs a network with no upstream`,
		);
	}
}

async function turnOnMobileData(agent: Agent): Promise<void> {
	await agent.setMobileData(true);
	await agent.waitUntil(() => agent.hasInternet(), {
		timeout: MOBILE_DATA_UP_MS,
		timeoutMsg: 'mobile data never reached the internet',
	});
}

describe('P2P sync on a Wi-Fi with no internet', () => {
	let alice: Agent;
	let bob: Agent;

	before(async function () {
		if (isRemoteMailbox()) this.skip();
		[alice, bob] = await setupAgents(this, [
			{ platform: 'android', mobileData: true },
			{ platform: 'android' },
		]);
		const [network] = wifiNetworks();
		if (network === undefined) this.skip();
		await Promise.all([alice, bob].map(agent => agent.setMobileData(false)));
		await createProfiles({ Alice: alice, Bob: bob });
		await exchangeContacts([alice, bob]);
		await killMailbox();
		for (const agent of [alice, bob]) await joinOfflineWifi(agent, network);
	});

	after(async () => {
		// Mobile data on is how a phone ships; the spec turned it off.
		await Promise.all([alice, bob].map(agent => agent?.setMobileData(true)));
	});

	it('syncs both ways without mobile data', async () => {
		await alice.directChatPage.composer.sendMessage('over the LAN');
		await bob.directChatPage.messages.waitForMessage('over the LAN');
		await bob.directChatPage.composer.sendMessage('back over the LAN');
		await alice.directChatPage.messages.waitForMessage('back over the LAN');
	});

	it("syncs both ways with mobile data on Alice's phone", async () => {
		await turnOnMobileData(alice);
		await alice.directChatPage.composer.sendMessage('with mobile data on');
		await bob.directChatPage.messages.waitForMessage('with mobile data on');
		await bob.directChatPage.composer.sendMessage('to mobile data');
		await alice.directChatPage.messages.waitForMessage('to mobile data');
	});
});
