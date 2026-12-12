/**
 * Content that shrinks above the viewport must leave a user who has scrolled up
 * reading exactly where they were: the messages on screen stay put.
 */
import type { Messages } from '../helpers/components/messages';
import { createProfiles } from '../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../helpers/flows/exchange-contacts';
import { exchangeContactsAndCreateGroup } from '../helpers/flows/exchange-contacts-and-create-group';
import { RENDER_SETTLE_WINDOW } from '../helpers/timeouts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const LONG_MESSAGE = Array.from({ length: 40 }, (_, i) => `long${i + 1}`).join(
	' word ',
);
const FILLERS = Array.from({ length: 80 }, (_, i) => `Filler ${i + 1}`);
const REQUESTS = Array.from({ length: 80 }, (_, i) => `Request ${i + 1}`);
const READ_INDEX = 30;

/** Where the message showing `text` sits on screen. Looked up by text:
 *  acceptance republishes a request message under a new hash. The scroll
 *  offset is no measure: accepting also swaps the accept bar below the
 *  viewport for the shorter composer, which the view must follow. */
async function locationOf(messages: Messages, text: string) {
	const message = await messages.messageWithText(text);
	return message!.wrapper.getLocation();
}

describe('Content shrinking above the viewport keeps the reading position', () => {
	let alice: Agent;
	let bob: Agent;
	let carol: Agent;

	before(async function () {
		[alice, bob, carol] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await exchangeContactsAndCreateGroup({ Alice: alice, Bob: bob });
		await createProfiles({ Carol: carol });
	});

	it('keeps Alice where she was reading when Bob deletes an older group message for everyone', async () => {
		await bob.homePage.chatListItem('mygroup').waitForExist();
		await bob.homePage.chatListItem('mygroup').click();
		await bob.groupChatPage.ready();
		await bob.groupChatPage.composer.sendMessage(LONG_MESSAGE);
		await alice.groupChatPage.messages.waitForMessage(LONG_MESSAGE);
		for (const text of FILLERS) {
			await alice.groupChatPage.composer.sendMessage(text);
		}
		await alice.groupChatPage.messages.waitForMessageStatus(
			FILLERS[FILLERS.length - 1],
			['delivered'],
		);
		const read = await alice.groupChatPage.messages.waitForMessage(
			FILLERS[READ_INDEX],
		);
		await read.scrollToCentre();
		await alice.groupChatPage.messages.scrollBottom.waitForDisplayed();
		const before = await locationOf(
			alice.groupChatPage.messages,
			FILLERS[READ_INDEX],
		);

		const deleted =
			await bob.groupChatPage.messages.waitForMessage(LONG_MESSAGE);
		await deleted.scrollToCentre();
		await deleted.deleteForEveryone();
		await alice.groupChatPage.messages.waitForDeleted(
			LONG_MESSAGE,
			await alice.tr('someoneDeletedThisMessage', { name: 'Bob' }),
		);

		await alice.pause(RENDER_SETTLE_WINDOW);
		expect(
			await locationOf(alice.groupChatPage.messages, FILLERS[READ_INDEX]),
		).toEqual(before);
	});

	it('keeps Alice where she was reading when she accepts Carol’s request', async () => {
		await alice.groupChatPage.back.click();
		await alice.homePage.ready();
		const link = await contactLinkOf(alice);
		await navigateToAddContact(carol);
		await carol.addContactPage.enterAddContactLink(link);
		await carol.directChatPage.ready();
		for (const text of REQUESTS) {
			await carol.directChatPage.composer.sendMessage(text);
		}

		await alice.homePage.openChat('Carol');
		await alice.directChatPage.toggleRequestMessages();
		await alice.directChatPage.messages.waitForMessage(
			REQUESTS[REQUESTS.length - 1],
		);
		const read = await alice.directChatPage.messages.waitForMessage(
			REQUESTS[READ_INDEX],
		);
		await read.scrollToCentre();
		await alice.directChatPage.messages.scrollBottom.waitForDisplayed();
		const before = await locationOf(
			alice.directChatPage.messages,
			REQUESTS[READ_INDEX],
		);

		await alice.directChatPage.acceptContactRequest();
		await alice.directChatPage.requestMessages.waitForExist({ reverse: true });

		await alice.pause(RENDER_SETTLE_WINDOW);
		expect(
			await locationOf(alice.directChatPage.messages, REQUESTS[READ_INDEX]),
		).toEqual(before);
	});
});
