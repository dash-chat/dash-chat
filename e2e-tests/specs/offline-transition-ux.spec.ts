/**
 * Offline UX E2E.
 *
 * Drives the per-message status indicator and the home page connection chip
 * through every visible state by suspending the global cloud mailbox and
 * toggling the per-agent local mailbox server underneath the running agents.
 *
 * Visible states under test:
 *   - Message status: "unsent" → "sending" → "mailbox" → "delivered"
 *   - Home chip:      cloud → pending → disconnected → local → cloud
 */
import { backToHome } from '../helpers/flows/back-to-home';
import { createProfiles } from '../helpers/flows/create-profiles';
import { exchangeContacts } from '../helpers/flows/exchange-contacts';
import { MAILBOX_HUNG_MS } from '../helpers/timeouts';
import {
	isRemoteMailbox,
	killMailbox,
	restartMailbox,
	resumeMailbox,
	suspendMailbox,
} from '../setup/mailbox-control';
import { type Agent, setupAgents } from '../setup/setup-agents';

async function openOfflineSettings(agent: Agent): Promise<void> {
	await agent.directChatPage.back.click();
	await agent.homePage.ready();
	await agent.mainTabbar.settingsTab.click();
	await agent.settingsPage.ready();
	await agent.settingsPage.offlineLink.click();
	await agent.offlinePage.ready();
}

async function returnToChat(agent: Agent, chatName: string): Promise<void> {
	if (await agent.offlinePage.back.isExisting()) {
		await agent.offlinePage.back.click();
		await agent.settingsPage.ready();
	}
	if (await agent.mainTabbar.chatsTab.isExisting()) {
		await agent.mainTabbar.chatsTab.click();
	}
	await agent.homePage.ready();
	await agent.homePage.openChat(chatName);
}

describe('Offline UX', () => {
	let agent1: Agent;
	let agent2: Agent;
	let mailboxSuspended = false;

	before(async function () {
		this.timeout(120_000);
		// The whole suite toggles the mailbox server's lifecycle, which is
		// impossible against a remote environment mailbox.
		if (isRemoteMailbox()) this.skip();
		// agent1 enables the local mailbox, which is desktop-only.
		[agent1, agent2] = await setupAgents(this, [
			{ platform: 'desktop' },
			{ platform: 'any' },
		]);
		// This leaves agent1 inside its direct chat with Bob — that's where
		// MessageStatusIndicator is mounted. The connection chip is on the home
		// page, so each case that reads it walks there and back.
		await createProfiles({ Alice: agent1, Bob: agent2 });
		await exchangeContacts([agent1, agent2]);
	});

	describe('cloud mailbox online', () => {
		it('sends a message, peer receives it, sender shows delivered, and the chip reads cloud and explains it', async () => {
			await agent1.directChatPage.composer.sendMessage('online hello');
			await agent2.directChatPage.messages.waitForMessage('online hello');

			// The peer received it, so the peer's ack must eventually flip the
			// indicator to the double check.
			await agent1.directChatPage.messages.waitForMessageStatus(
				'online hello',
				['delivered'],
			);
			await backToHome([agent1]);
			const indicator = agent1.homePage.connectionStatusIndicator;
			expect(await indicator.status()).toBe('cloud');

			await indicator.expectModes({ isolated: false, internet: 'connected' });
			await agent1.homePage.openChat('Bob');
		});
	});

	describe('cloud mailbox stopped', () => {
		before(async () => {
			suspendMailbox();
			mailboxSuspended = true;

			// Start with agent2 offline because we mostly want agent1 to be isolated
			await agent2.stopApp();
		});

		after(async () => {
			if (mailboxSuspended) {
				resumeMailbox();
				mailboxSuspended = false;
			}
			await agent2.startApp();
			await returnToChat(agent2, 'Alice');
		});

		it('chip reads pending after the first failed poll, and clicking it explains the state', async () => {
			await backToHome([agent1]);
			const indicator = agent1.homePage.connectionStatusIndicator;
			await indicator.waitForStatus(
				'pending',
				MAILBOX_HUNG_MS,
				'the chip did not read pending after the first failed poll',
			);

			await indicator.expectModes({ isolated: false, internet: 'searching' });
			await agent1.homePage.openChat('Bob');
		});

		it('new messages start as unsent, then downgrade to sending', async () => {
			await agent1.directChatPage.composer.sendMessage('offline hello');
			// The binary under test shows the unsent spinner for 15s before the
			// downgrade (MessageStatusIndicator's e2e window), so it must be
			// visible right after the send. Keep this timeout well under that
			// window or the poll races the downgrade.
			await agent1.waitUntil(
				async () => {
					const status = await agent1.directChatPage.lastMessageStatus();
					return status === 'unsent';
				},
				{
					timeout: 8_000,
					timeoutMsg: 'message never showed the unsent status after sending',
				},
			);
			await agent1.waitUntil(async () => {
				const status = await agent1.directChatPage.lastMessageStatus();
				return status === 'sending';
			});
			await agent1.pause(5_000);
			expect(await agent1.directChatPage.lastMessageStatus()).toBe('sending');
		});

		// A suspended mailbox fails each request at timeout=20s and the chip
		// flips on the second failure, around ~45s. Pad on top so a slow
		// runner doesn't false-fail.
		it('chip flips to "disconnected", clicking it opens the explainer dialog, and the close button dismisses it', async () => {
			await backToHome([agent1]);
			const indicator = agent1.homePage.connectionStatusIndicator;
			await agent1.waitUntil(
				async () => (await indicator.status()) === 'disconnected',
				{ timeout: 90_000, interval: 1_000 },
			);

			// Which of the two the dialog says is down to the host: a Wi-Fi
			// network without internet when it is on one, isolation on a wire.
			const wifiNetwork = await indicator.wifiNetwork();
			const wifiWithoutInternet = wifiNetwork.address !== '';
			await indicator.expectModes({
				isolated: !wifiWithoutInternet,
				wifiWithoutInternet,
				internet: 'failed',
				localHub: 'searching',
				phoneToPhone: 'searching',
			});
			if (wifiWithoutInternet) await indicator.expectWifiWithoutInternetHelp();
			await agent1.homePage.openChat('Bob');
		});

		describe('with local mailbox enabled on the sender', () => {
			before(async function () {
				this.timeout(60_000);
				await openOfflineSettings(agent1);
				await agent1.offlinePage.setLocalMailboxEnabled(true);
				await returnToChat(agent1, 'Bob');
			});

			after(async () => {
				await openOfflineSettings(agent1);
				await agent1.offlinePage.setLocalMailboxEnabled(false);
				await returnToChat(agent1, 'Bob');
			});

			it('chip switches from "disconnected" to "local" once the local mailbox is discovered, and the dialog reports the local-mailbox state', async () => {
				await backToHome([agent1]);
				const indicator = agent1.homePage.connectionStatusIndicator;
				await agent1.waitUntil(
					async () => (await indicator.status()) === 'local',
					{ timeout: 60_000 },
				);

				await indicator.expectModes({
					isolated: false,
					internet: 'failed',
					localHub: 'connected',
				});
				await indicator.waitForLocalHubCount(
					1,
					30_000,
					'the dialog did not name one local hub',
				);
				await agent1.homePage.openChat('Bob');
			});

			it('a new message advances to the "mailbox" icon once the local mailbox holds it', async () => {
				await agent1.directChatPage.composer.sendMessage('local hello');
				await agent1.directChatPage.messages.waitForMessageStatus(
					'local hello',
					// Only agent1 reaches the local mailbox, so the message can't
					// become delivered — it settles on 'mailbox'.
					['mailbox'],
				);
			});
		});
	});

	describe('cloud mailbox back online', () => {
		it('chip reads cloud again and the pending message advances to delivered once the peer receives it', async () => {
			await backToHome([agent1]);
			await agent1.waitUntil(
				async () =>
					(await agent1.homePage.connectionStatusIndicator.status()) ===
					'cloud',
				{ timeout: 30_000 },
			);
			await agent1.homePage.openChat('Bob');
			await agent2.directChatPage.messages.waitForMessage('offline hello');
			await agent1.directChatPage.messages.waitForMessageStatus(
				'offline hello',
				['delivered'],
				30_000,
				true,
			);
		});
	});

	// A burst of messages whose delivery statuses differ must not collapse into
	// one visual group with a single indicator on the last message: the last
	// message of every run of equal statuses renders an indicator, and the
	// extra indicators disappear once the statuses converge again.
	describe('messages with different delivery statuses', () => {
		before(async function () {
			this.timeout(60_000);
			await openOfflineSettings(agent1);
			await agent1.offlinePage.setLocalMailboxEnabled(true);
			await returnToChat(agent1, 'Bob');
		});

		after(async function () {
			this.timeout(60_000);
			if (mailboxSuspended) {
				resumeMailbox();
				mailboxSuspended = false;
			}

			await openOfflineSettings(agent1);
			await agent1.offlinePage.setLocalMailboxEnabled(false);
			await returnToChat(agent1, 'Bob');
		});

		it('show one indicator per status so every status stays visible', async function () {
			this.timeout(120_000);
			await agent1.directChatPage.composer.sendMessage('split delivered');
			await agent1.directChatPage.messages.waitForMessageStatus(
				'split delivered',
				['delivered'],
			);

			suspendMailbox();
			mailboxSuspended = true;

			await agent2.stopApp();

			await agent1.directChatPage.composer.sendMessage('split mailbox');
			// Generous timeout: the just-enabled local mailbox may still be
			// waiting on mDNS discovery before it can hold the message.
			await agent1.directChatPage.messages.waitForMessageStatus(
				'split mailbox',
				['mailbox'],
				30_000,
			);

			await openOfflineSettings(agent1);
			await agent1.offlinePage.setLocalMailboxEnabled(false);
			await returnToChat(agent1, 'Bob');
			await agent1.directChatPage.composer.sendMessage('split sending');
			await agent1.directChatPage.messages.waitForMessageStatus(
				'split sending',
				['sending'],
			);

			// The sends above land within the one-minute grouping window, so
			// only the last message of the group would carry an indicator if
			// statuses were ignored. Every message must show its own status.
			expect(
				await agent1.directChatPage.messages.messageStatusFor('split mailbox'),
			).toBe('mailbox');
			expect(
				await agent1.directChatPage.messages.messageStatusFor(
					'split delivered',
				),
			).toBe('delivered');
		});

		it('show only the last indicator once the statuses converge', async function () {
			this.timeout(60_000);
			resumeMailbox();
			mailboxSuspended = false;

			await agent2.startApp();
			await returnToChat(agent2, 'Alice');

			await agent1.directChatPage.messages.waitForMessageStatus(
				'split sending',
				['delivered'],
			);
			// "split mailbox" and "split sending" were sent seconds apart, so
			// they share a group: once both are delivered their runs merge and
			// only the group's last message keeps an indicator.
			await agent1.waitUntil(
				async () =>
					(await agent1.directChatPage.messages.messageStatusFor(
						'split mailbox',
					)) === null,
				{
					timeoutMsg:
						'converged message kept its indicator instead of merging back into the group',
				},
			);
		});
	});

	// Regression: a message delivered to the cloud must still read as delivered
	// after the app restarts while the cloud mailbox is unreachable. The cloud
	// mailbox id is resolved from the live server, so on a cold start against an
	// unreachable server it can't be re-resolved — but the delivered status is
	// recorded in persisted sync state and must survive regardless.
	describe('app restarts while the cloud mailbox is unreachable', () => {
		let mailboxKilled = false;

		after(async function () {
			if (!mailboxKilled) return;
			this.timeout(60_000);
			await restartMailbox();
			mailboxKilled = false;
		});

		it('a message at the mailbox still shows its status after restarting with the mailbox down', async function () {
			this.timeout(120_000);
			// Deliver a fresh message to the cloud right now (mailbox is online).
			// It may already advance to 'delivered' if the peer's ack races in.
			await agent1.directChatPage.composer.sendMessage('restart hello');
			await agent1.directChatPage.messages.waitForMessageStatus(
				'restart hello',
				['mailbox', 'delivered'],
			);

			// Kill the cloud mailbox so it is unreachable, then cold-start the app.
			// On boot the app re-resolves the cloud mailbox id from the live server;
			// with the server down it never can, but the delivered status lives in
			// persisted sync state and must survive.
			await killMailbox();
			mailboxKilled = true;
			await agent1.restart();

			await agent1.homePage.ready();
			await agent1.homePage.openChat('Bob');
			await agent1.directChatPage.ready();

			let status =
				await agent1.directChatPage.messageStatusFor('restart hello');
			await agent1.waitUntil(
				async () => {
					status =
						await agent1.directChatPage.messageStatusFor('restart hello');
					return status !== null;
				},
				{
					timeout: 15_000,
					interval: 500,
					timeoutMsg: 'message status indicator never rendered after restart',
				},
			);
			expect(['mailbox', 'delivered']).toContain(status);
		});
	});
});
