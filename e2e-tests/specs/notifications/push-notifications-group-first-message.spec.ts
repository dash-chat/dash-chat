import {
	type NotificationHelper,
	notificationHelperFor,
} from '../../helpers/components/notifications';
import { backToHome } from '../../helpers/flows/back-to-home';
import { createProfiles } from '../../helpers/flows/create-profiles';
import { exchangeContacts } from '../../helpers/flows/exchange-contacts';
import { createGroup } from '../../helpers/flows/exchange-contacts-and-create-group';
import { pushTestingEnabled } from '../../setup/push-server';
import { type Agent, setupAgents } from '../../setup/setup-agents';

/**
 * Reproduction: a message sent before the receiver's device is subscribed to
 * its topic on the push server is never announced.
 *
 * The device learns of a group from the push for its invitation, and only then
 * subscribes to the group's topic. A message already sent by then wakes no
 * one. The push handler fetches it along with the rest of the group, but
 * announces only the invitation.
 *
 * Groups are one case: syncing any topic can reveal another, and each has the
 * same gap between its first messages and its subscription.
 *
 * The sender is a desktop because it writes within the second it creates the
 * group. A phone is slow enough for the subscription to come first.
 *
 *   PHONES=ios just e2e run notifications/push-notifications-group-first-message
 */
describe('Message sent before its group is subscribed to for pushes', () => {
	let rex: Agent;
	let zoe: Agent;
	let notifications: NotificationHelper;

	before(async function () {
		if (!pushTestingEnabled()) this.skip();
		[rex, zoe] = await setupAgents(this, [
			{ platform: 'mobile' },
			{ platform: 'desktop' },
		]);
		notifications = notificationHelperFor(rex);
		await createProfiles({ Rex: rex, Zoe: zoe });
		await exchangeContacts([rex, zoe]);
		await backToHome([rex, zoe]);
	});

	it('announces the first message of a group created while the app was in the background', async () => {
		const groupName = `Group ${Date.now()}`;
		const message = `hi FIRST_${Date.now()}`;

		await rex.pause(1_000);
		await rex.backgroundApp();

		await createGroup(zoe, groupName, ['Rex']);
		await zoe.groupChatPage.composer.sendMessage(message);

		await expect(notifications).toHaveDelivered({
			title: 'Zoe',
			body: message,
			conversation: groupName,
		});
	});
});
