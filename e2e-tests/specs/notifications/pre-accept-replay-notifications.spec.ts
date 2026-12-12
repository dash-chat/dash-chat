/**
 * Messages a contact request carried are not announced again once it is
 * accepted.
 *
 * Accepting makes the requester republish what they wrote before acceptance
 * into the chat's space. Each copy is a new operation, and notifications are
 * told apart by operation, so the recipient was notified about messages they
 * had already read in the request.
 *
 * Needs a physical Android recipient (its notifications are read through
 * dumpsys) and a Firebase service-account key:
 *   PHONES=android just e2e run notifications/pre-accept-replay-notifications
 */
import {
	type NotificationHelper,
	notificationHelperFor,
} from '../../helpers/components/notifications';
import { createProfiles } from '../../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../../helpers/flows/exchange-contacts';
import { SYNC_TIMEOUT } from '../../helpers/timeouts';
import { pushTestingEnabled } from '../../setup/push-server';
import { type Agent, setupAgents } from '../../setup/setup-agents';

const SEEN = ['Seen before accepting 1', 'Seen before accepting 2'];
const AFTER = 'Sent after accepting';

describe('Messages read in a contact request are not announced again', () => {
	let bob: Agent;
	let alice: Agent;
	let notifications: NotificationHelper;

	before(async function () {
		if (!pushTestingEnabled()) this.skip();
		[bob, alice] = await setupAgents(this, [
			{ platform: 'android' },
			{ platform: 'desktop' },
		]);
		notifications = notificationHelperFor(bob);
		await createProfiles({ Alice: alice, Bob: bob });
		const bobsLink = await contactLinkOf(bob);
		await navigateToAddContact(alice);
		await alice.addContactPage.enterAddContactLink(bobsLink);
		await alice.directChatPage.ready();
		for (const text of SEEN) {
			await alice.directChatPage.composer.sendMessage(text);
		}
	});

	it('announces only the message Alice sends after Bob accepted', async () => {
		await bob.homePage.openChat('Alice');
		await bob.directChatPage.requestMessagesToggle.waitForExist();
		await bob.directChatPage.toggleRequestMessages();
		for (const text of SEEN) {
			await bob.directChatPage.messages.waitForMessage(text);
		}
		const requestCopy = await alice.directChatPage.messages.waitForMessage(
			SEEN[1],
		);

		// Alice stays away until Bob has left the app, so her republished copies
		// reach him in the background, where they would be announced.
		await alice.stopApp();
		await bob.directChatPage.acceptContactRequest();
		await bob.directChatPage.composer.messageInput.waitForExist();
		await notifications.clear();
		await bob.backgroundApp();
		await alice.startApp();

		// The copy in the space is shown in place of the request's once Alice
		// has republished it; her new message then follows the copies in her
		// log, so Bob's device has handled them by the time it shows.
		await alice.homePage.openChat('Bob');
		await alice.waitUntil(
			async () =>
				(await alice.directChatPage.messages.messageWithText(SEEN[1]))?.hash !==
				requestCopy.hash,
			{
				timeout: SYNC_TIMEOUT,
				timeoutMsg: 'Alice never republished the request messages',
			},
		);
		await alice.directChatPage.composer.sendMessage(AFTER);

		const shown = await notifications.waitForDelivered(all =>
			all.some(n => n.texts.some(text => text.includes(AFTER))),
		);
		const announcedAgain = shown
			.flatMap(n => n.texts)
			.filter(text => SEEN.some(seen => text.includes(seen)));
		expect(announcedAgain).toEqual([]);
	});
});
