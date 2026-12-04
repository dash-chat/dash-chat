import {
	type Me,
	MockBackend,
	type Person,
	chatIdForDevices,
	minutesAgo,
} from 'dash-chat-mock';
import type { ChatId } from 'dash-chat-stores';

export const ME: Me = {
	agentId: 'aa'.repeat(32),
	deviceId: 'bb'.repeat(32),
	deviceGroupTopic: 'cc'.repeat(32),
	inboxTopic: 'dd'.repeat(32),
};

export const ALICE = {
	agentId: '01'.repeat(32),
	deviceId: '11'.repeat(32),
	name: 'Alice',
	surname: 'Johnson',
	about: 'Signal enthusiast',
};

export const BOB = {
	agentId: '02'.repeat(32),
	deviceId: '12'.repeat(32),
	name: 'Bob',
	surname: 'Smith',
	about: 'Privacy advocate',
};

export const CAROL = {
	agentId: '03'.repeat(32),
	deviceId: '13'.repeat(32),
	name: 'Carol',
	surname: undefined,
	about: 'Encrypted by default',
};

/** A contact with no messages. */
export const DAVE = {
	agentId: '04'.repeat(32),
	deviceId: '14'.repeat(32),
	name: 'Dave',
	surname: 'Wilson',
	about: undefined,
};

export const CONTACTS = [ALICE, BOB, CAROL, DAVE];

/** Who sent me a contact request I have not accepted. */
export const EVE = {
	agentId: '05'.repeat(32),
	deviceId: '15'.repeat(32),
	name: 'Eve',
	surname: 'Taylor',
};

export const GROUP_CHAT_ID: ChatId = 'ee'.repeat(32);

export function directChatId(contact: Person): ChatId {
	return chatIdForDevices(ME.deviceId, contact.deviceId);
}

/** My device, nobody having set it up yet. */
export function emptyBackend(): MockBackend {
	return new MockBackend(ME, [...CONTACTS, EVE]);
}

/** My device with my profile, my contacts with a few messages each, and Eve's
 * contact request. */
export function demoBackend(): MockBackend {
	const backend = emptyBackend();
	backend.profileOperation(
		ME,
		{
			name: 'You',
			surname: undefined,
			avatar: undefined,
			about: 'Testing preview mode',
		},
		minutesAgo(120),
	);
	for (const contact of CONTACTS) {
		backend.profileOperation(
			contact,
			{
				name: contact.name,
				surname: contact.surname,
				avatar: undefined,
				about: contact.about,
			},
			minutesAgo(100),
		);
	}
	CONTACTS.forEach((contact, i) => {
		backend.addContact(contact, minutesAgo(90 - i));
	});

	const aliceChat = directChatId(ALICE);
	backend.textMessage(
		ALICE,
		aliceChat,
		'Hey! Have you tried the new encrypted messaging?',
		minutesAgo(30),
	);
	backend.textMessage(
		ME,
		aliceChat,
		'Yes! The p2p sync is working great.',
		minutesAgo(28),
	);
	backend.textMessage(
		ALICE,
		aliceChat,
		'I love that it works offline too',
		minutesAgo(25),
	);
	backend.textMessage(
		ME,
		aliceChat,
		'Absolutely. No servers needed!',
		minutesAgo(20),
	);
	backend.textMessage(
		ALICE,
		aliceChat,
		'See you at the meetup tomorrow?',
		minutesAgo(5),
	);

	const bobChat = directChatId(BOB);
	backend.textMessage(
		BOB,
		bobChat,
		'Check out this article on E2EE',
		minutesAgo(60),
	);
	backend.textMessage(
		ME,
		bobChat,
		'Thanks, will read it later!',
		minutesAgo(55),
	);

	backend.textMessage(
		CAROL,
		directChatId(CAROL),
		'Welcome to Dash Chat!',
		minutesAgo(180),
	);

	backend.write(
		EVE.deviceId,
		ME.inboxTopic,
		{
			type: 'Inbox',
			payload: {
				type: 'ContactRequest',
				payload: {
					agent_id: EVE.agentId,
					reply_topic: ME.inboxTopic,
					direct_chat_id: chatIdForDevices(ME.deviceId, EVE.deviceId),
					expires_at: (Date.now() + 7 * 24 * 60 * 60_000) * 1000,
					profile: {
						name: EVE.name,
						surname: EVE.surname,
						avatar: undefined,
						about: undefined,
					},
				},
			},
		},
		minutesAgo(10),
	);
	return backend;
}

/** My device with nothing but my own profile, as right after onboarding. */
export function backendWithOnlyMyProfile(): MockBackend {
	const backend = emptyBackend();
	backend.profileOperation(ME, {
		name: 'You',
		surname: undefined,
		avatar: undefined,
		about: undefined,
	});
	return backend;
}

/** The demo device with a group I created and run: Alice and Bob from the
 * start, Carol added and removed, Alice promoted and demoted, Bob gone of his
 * own accord. */
export function backendWithMyGroup(): MockBackend {
	const backend = demoBackend();
	backend.createGroup(GROUP_CHAT_ID, ME, [ME, ALICE, BOB], minutesAgo(50));
	backend.addToGroup(GROUP_CHAT_ID, ME, CAROL, minutesAgo(40));
	backend.promote(GROUP_CHAT_ID, ME, ALICE, minutesAgo(30));
	backend.removeFromGroup(GROUP_CHAT_ID, BOB, BOB, minutesAgo(20));
	backend.demote(GROUP_CHAT_ID, ME, ALICE, minutesAgo(15));
	backend.removeFromGroup(GROUP_CHAT_ID, ME, CAROL, minutesAgo(10));
	backend.describeGroup(
		GROUP_CHAT_ID,
		'Hiking club',
		[ME, ALICE, DAVE],
		[ME],
		minutesAgo(49),
	);
	return backend;
}
