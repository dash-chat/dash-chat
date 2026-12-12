/**
 * Accepting a contact request republishes the requester's request messages
 * into the chat's space. A message she already sent must not show as unsent
 * again while its copy there is still on its way to the mailbox.
 */
import { createProfiles } from '../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../helpers/flows/exchange-contacts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const REQUEST_MESSAGE = 'Hi Bob, it is Alice';

describe('Pre-accept: the delivery status of a request message on acceptance', () => {
	let alice: Agent;
	let bob: Agent;

	before(async function () {
		[alice, bob] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await createProfiles({ Alice: alice, Bob: bob });
	});

	it('goes from mailbox to delivered without going back to unsent', async () => {
		const link = await contactLinkOf(bob);
		await navigateToAddContact(alice);
		await alice.addContactPage.enterAddContactLink(link);
		await alice.directChatPage.ready();
		await alice.directChatPage.composer.sendMessage(REQUEST_MESSAGE);
		await alice.directChatPage.messages.waitForMessageStatus(REQUEST_MESSAGE, [
			'mailbox',
		]);
		await alice.directChatPage.messages.recordMessageStatuses(REQUEST_MESSAGE);

		await bob.homePage.openChat('Alice');
		await bob.directChatPage.acceptContactRequest();
		await alice.directChatPage.messages.waitForMessageStatus(REQUEST_MESSAGE, [
			'delivered',
		]);

		expect(
			await alice.directChatPage.messages.recordedMessageStatuses(),
		).toEqual(['mailbox', 'delivered']);
	});
});
