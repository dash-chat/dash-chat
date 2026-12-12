/**
 * Accepting a contact request republishes the requester's request messages
 * into the chat's space, with new hashes. The unread divider the accepter saw
 * above them must stay there.
 */
import { createProfiles } from '../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../helpers/flows/exchange-contacts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const REQUEST_MESSAGES = ['Hi Bob, it is Alice', 'We met at the market'];

describe('Pre-accept: the unread divider on acceptance', () => {
	let alice: Agent;
	let bob: Agent;

	before(async function () {
		[alice, bob] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await createProfiles({ Alice: alice, Bob: bob });
	});

	it('stays above the request messages once Bob accepts', async () => {
		const link = await contactLinkOf(bob);
		await navigateToAddContact(alice);
		await alice.addContactPage.enterAddContactLink(link);
		await alice.directChatPage.ready();
		for (const text of REQUEST_MESSAGES) {
			await alice.directChatPage.composer.sendMessage(text);
		}

		await bob.homePage.openChat('Alice');
		await bob.directChatPage.ready();
		await bob.directChatPage.toggleRequestMessages();
		await bob.directChatPage.messages.waitForMessage(
			REQUEST_MESSAGES[REQUEST_MESSAGES.length - 1],
		);
		await bob.directChatPage.messages.unreadDivider.waitForExist();
		const divider = await bob.directChatPage.messages.unreadDividerText();

		await bob.directChatPage.acceptContactRequest();
		await alice.directChatPage.messages.waitForMessageStatus(
			REQUEST_MESSAGES[REQUEST_MESSAGES.length - 1],
			['delivered'],
		);

		expect(await bob.directChatPage.messages.unreadDividerText()).toBe(divider);
	});
});
