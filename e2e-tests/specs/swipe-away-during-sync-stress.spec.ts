/**
 * Swiping a backgrounded Android app out of recents with background mode on
 * destroys its activity while the node keeps syncing. Every synced operation
 * reads the settings through the path plugin, and a plugin call landing
 * between wry dropping the activity and the process exiting must not panic
 * with "no available activity". Alice keeps messages streaming in so that one
 * lands there.
 */
import { createProfiles } from '../helpers/flows/create-profiles';
import { exchangeContacts } from '../helpers/flows/exchange-contacts';
import {
	isAndroidAppRunning,
	swipeAwayAndroidApp,
} from '../setup/platforms/android';
import { type Agent, setupAgents } from '../setup/setup-agents';
import { deviceUdid } from '../setup/webview';

const SWIPES = 30;
const MESSAGES_PER_SWIPE = 7;
const MESSAGES_BEFORE_SWIPE = 3;
const LOGCAT_SETTLE_MS = 2_000;
// A native abort on the way out keeps the process up while its tombstone is
// written, and a relaunch before it is gone finds no webview.
const PROCESS_EXIT_TIMEOUT_MS = 90_000;

function panicLine(log: string): string | undefined {
	return log.split('\n').find(line => line.includes('no available activity'));
}

async function sendMessages(alice: Agent, from: number, to: number) {
	for (let i = from; i < to; i++) {
		await alice.directChatPage.composer.sendMessage(`streaming ${i}`);
	}
}

describe('Swipe-away during sync on Android', function () {
	this.timeout(600_000);

	let bob: Agent;
	let alice: Agent;

	before(async function () {
		if (process.env.E2E_STRESS !== '1') this.skip();
		[bob, alice] = await setupAgents(this, [
			{ platform: 'android' },
			{ platform: 'desktop' },
		]);
		await createProfiles({ Bob: bob, Alice: alice });
		await exchangeContacts([bob, alice]);
		await bob.directChatPage.back.click();
		await bob.homePage.ready();
		await bob.mainTabbar.settingsTab.click();
		await bob.settingsPage.ready();
		await bob.settingsPage.offlineLink.click();
		await bob.offlinePage.ready();
		await bob.offlinePage.setBackgroundModeEnabled(true);
	});

	it('does not crash when swiped away while messages arrive', async () => {
		for (let swipe = 0; swipe < SWIPES; swipe++) {
			await bob.backgroundApp();
			const first = swipe * MESSAGES_PER_SWIPE;
			await sendMessages(alice, first, first + MESSAGES_BEFORE_SWIPE);
			const rest = sendMessages(
				alice,
				first + MESSAGES_BEFORE_SWIPE,
				first + MESSAGES_PER_SWIPE,
			);
			// The webview goes with the activity, and the session must not be
			// driving it when it does.
			await bob.switchContext('NATIVE_APP');
			swipeAwayAndroidApp(deviceUdid(bob));
			await rest;
			await bob.waitUntil(async () => !isAndroidAppRunning(deviceUdid(bob)), {
				timeout: PROCESS_EXIT_TIMEOUT_MS,
				timeoutMsg: `Bob's process outlived swipe ${swipe + 1}`,
			});
			await bob.pause(LOGCAT_SETTLE_MS);
			const panic = panicLine(bob.readLog());
			if (panic !== undefined) {
				throw new Error(`Bob crashed on swipe ${swipe + 1}: ${panic}`);
			}
			await bob.startApp();
		}
	});
});
