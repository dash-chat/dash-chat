import { exchangeContactsAndCreateGroup } from '../../helpers/flows/exchange-contacts-and-create-group';
import { SYNC_TIMEOUT } from '../../helpers/timeouts';
import { type Agent, setupAgents } from '../../setup/setup-agents';

const FILLER_MESSAGES = 23;
// The chat loads older pages until they reach well above what is in view, so
// the newest page alone has to be taller than that.
const FILLER_LINES = '\nfiller line'.repeat(15);

describe('Group messages paging', () => {
	let agent1: Agent;
	let agent2: Agent;

	before(async function () {
		[agent1, agent2] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await exchangeContactsAndCreateGroup({ Alice: agent1, Bob: agent2 });
	});

	it('opens on the newest messages and loads the older ones on scrolling up', async () => {
		await agent1.groupChatPage.composer.sendMessage('first of many');
		for (let i = 1; i <= FILLER_MESSAGES; i++) {
			await agent1.groupChatPage.composer.sendMessage(
				`filler ${i}.${FILLER_LINES}`,
			);
		}
		await agent1.groupChatPage.composer.sendMessage('last of many');

		await agent2.homePage.chatListItem('mygroup').waitForExist({
			timeout: SYNC_TIMEOUT,
		});
		await agent2.homePage.chatListItem('mygroup').click();
		await agent2.groupChatPage.ready();
		await agent2.groupChatPage.messages.waitForMessage('last of many');

		// A chat opens with all its unread messages loaded, so only opening it
		// again once they are read shows the page it opens on.
		await agent2.groupChatPage.back.click();
		await agent2.homePage.unreadBadge.waitForDisplayed({ reverse: true });
		await agent2.homePage.chatListItem('mygroup').click();
		await agent2.groupChatPage.ready();
		await agent2.groupChatPage.messages.waitForMessage('last of many');
		await agent2.groupChatPage.messages.waitForMessageGone('first of many');

		await agent2.groupChatPage.scroll.scrollToTop();
		await agent2.groupChatPage.messages.waitForMessage('first of many');
	});
});
