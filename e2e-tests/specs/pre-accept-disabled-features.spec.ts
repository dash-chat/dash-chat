/**
 * Pre-accept disabled features E2E — while a contact request is unanswered the
 * requester can only send text, and the recipient can only read the request's
 * messages: no attachments, replies, reactions or deletes until it is accepted.
 */
import { createProfiles } from '../helpers/flows/create-profiles';
import { navigateToAddContact } from '../helpers/flows/exchange-contacts';
import { RENDER_SETTLE_WINDOW } from '../helpers/timeouts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const REQUEST_MESSAGE = 'Hello before accept!';
const ACCEPTED_MESSAGE = 'Hello after accept!';

describe('Pre-accept disabled features', () => {
	let agent1: Agent;
	let agent2: Agent;
	let requestMessageHash: string;

	before(async function () {
		[agent1, agent2] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await createProfiles({ Alice: agent1, Bob: agent2 });
		// One-directional on purpose: Bob does not add Alice back, so the
		// request stays pending.
		await navigateToAddContact(agent1);
		await navigateToAddContact(agent2);
		const bobLink = await agent2.addContactPage.getAddContactLink();
		await agent1.addContactPage.enterAddContactLink(bobLink);
		await agent1.directChatPage.ready();
		await agent2.addContactPage.back.click();
		await agent2.newMessagePage.back.click();
		await agent2.homePage.ready();
	});

	it('hides the attachment controls from Alice while her request is pending', async () => {
		const composer = agent1.directChatPage.composer;
		await composer.messageInput.waitForExist();
		await composer.attachMenuTrigger.waitForExist({ reverse: true });
		await composer.voiceRecordButton.waitForExist({ reverse: true });
		await composer.cameraButton.waitForExist({ reverse: true });
	});

	it('ignores a photo Alice pastes while her request is pending', async () => {
		const composer = agent1.directChatPage.composer;
		await composer.pastePhotoWithoutWaiting('preaccept');
		await agent1.pause(RENDER_SETTLE_WINDOW);
		expect(await composer.hasMediaPreview()).toBe(false);
	});

	it('still lets Alice send text', async () => {
		await agent1.directChatPage.composer.sendMessage(REQUEST_MESSAGE);
		await agent1.directChatPage.messages.waitForMessage(REQUEST_MESSAGE);
	});

	it('lets Bob copy a request message, but not reply to, react to or delete it', async () => {
		await agent2.homePage.openChat('Alice');
		await agent2.directChatPage.requestMessagesToggle.waitForExist();
		await agent2.directChatPage.toggleRequestMessages();
		const message =
			await agent2.directChatPage.messages.waitForMessage(REQUEST_MESSAGE);
		requestMessageHash = message.hash;

		await message.openActions();
		expect(await message.hoverReactButton.isExisting()).toBe(false);
		expect(await message.hoverReplyButton.isExisting()).toBe(false);
		expect(await message.quickReactionBar.isDisplayed()).toBe(false);
		expect(await message.replyAction.isExisting()).toBe(false);
		expect(await message.deleteAction.isExisting()).toBe(false);

		await message.copyAction.waitForClickable();
		await message.copyAction.click();
		await message.actionsMenu.waitForDisplayed({ reverse: true });
	});

	it('gives Alice the attachment controls back once Bob accepts', async () => {
		await agent2.directChatPage.acceptContactRequest();
		await agent2.directChatPage.composer.messageInput.waitForExist();
		const composer = agent1.directChatPage.composer;
		await composer.attachMenuTrigger.waitForExist();
		await composer.voiceRecordButton.waitForExist();
	});

	it('gives Bob the message actions back once he has accepted', async () => {
		// Accepting moves Bob to the settled chat; a message Alice sends there
		// shows he has arrived before the request message is looked up again.
		await agent1.directChatPage.composer.sendMessage(ACCEPTED_MESSAGE);
		await agent2.directChatPage.messages.waitForMessage(ACCEPTED_MESSAGE);
		// Alice republishes the request message into the settled chat, which
		// gives Bob's row a new hash, before or after her next message arrives.
		await agent2.waitUntil(
			async () => {
				const republished =
					await agent2.directChatPage.messages.messageWithText(REQUEST_MESSAGE);
				return republished !== null && republished.hash !== requestMessageHash;
			},
			{
				timeoutMsg: 'the request message kept the hash it had before accepting',
			},
		);
		const message =
			await agent2.directChatPage.messages.waitForMessage(REQUEST_MESSAGE);

		await message.openReactionBar();
		await message.openActions();
		await message.replyAction.waitForExist();
		await message.deleteAction.waitForExist();
	});
});
