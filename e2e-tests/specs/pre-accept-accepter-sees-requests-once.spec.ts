/**
 * Once a contact request is accepted, the requester republishes its request
 * messages into the chat. The acceptor must keep seeing each of them once,
 * and none may stay unread.
 */
import { backToHome } from '../helpers/flows/back-to-home';
import { createProfiles } from '../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../helpers/flows/exchange-contacts';
import { RENDER_SETTLE_WINDOW } from '../helpers/timeouts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const REQUEST_MESSAGES = Array.from(
	{ length: 10 },
	(_, i) => `Request message ${i + 1}`,
);
const LAST_MESSAGE = REQUEST_MESSAGES[REQUEST_MESSAGES.length - 1];

describe('Pre-accept: the acceptor sees each request message once', () => {
	let alice: Agent;
	let bob: Agent;
	let carol: Agent;

	/** Alice sends a contact request with every request message to the agent
	 *  whose contact link is `link`, and goes back home. */
	async function requestFromAlice(link: string): Promise<void> {
		await navigateToAddContact(alice);
		await alice.addContactPage.enterAddContactLink(link);
		await alice.directChatPage.ready();
		for (const text of REQUEST_MESSAGES) {
			await alice.directChatPage.composer.sendMessage(text);
		}
		await alice.directChatPage.messages.waitForMessageStatus(LAST_MESSAGE, [
			'mailbox',
			'delivered',
		]);
		await backToHome([alice]);
	}

	/** `acceptor`, called `name`, accepts Alice's request, her messages are
	 *  replayed into the chat, and `acceptor` shows each of them once, all
	 *  read. */
	async function acceptAndExpectEachMessageOnce(
		acceptor: Agent,
		name: string,
	): Promise<void> {
		await acceptor.homePage.openChat('Alice');
		await acceptor.directChatPage.requestMessagesToggle.waitForExist();
		await acceptor.directChatPage.toggleRequestMessages();
		await acceptor.directChatPage.messages.waitForMessage(LAST_MESSAGE);
		await acceptor.directChatPage.acceptContactRequest();

		await alice.homePage.openChat(name);
		await alice.directChatPage.messages.waitForMessageStatus(LAST_MESSAGE, [
			'delivered',
		]);
		await backToHome([alice]);

		await acceptor.pause(RENDER_SETTLE_WINDOW);
		const texts = (await acceptor.directChatPage.messages.renderedMessages())
			.map(message => message.text)
			.filter(text => text !== null && REQUEST_MESSAGES.includes(text));
		expect(texts).toEqual(REQUEST_MESSAGES);

		await backToHome([acceptor]);
		expect(await acceptor.homePage.chatRows()).toEqual([
			{ title: 'Alice', unread: 0 },
		]);
	}

	before(async function () {
		[alice, bob, carol] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await createProfiles({ Alice: alice, Bob: bob, Carol: carol });
	});

	it('shows each request message once to Bob, online while they are republished', async () => {
		await requestFromAlice(await contactLinkOf(bob));
		await acceptAndExpectEachMessageOnce(bob, 'Bob');
	});

	it('shows each request message once to Carol, offline while they were sent', async () => {
		const link = await contactLinkOf(carol);
		await carol.stopApp();
		await requestFromAlice(link);
		await carol.startApp();
		await carol.homePage.ready();
		await acceptAndExpectEachMessageOnce(carol, 'Carol');
	});
});
