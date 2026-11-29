import {
	type Me,
	MockBackend,
	type Person,
	chatIdForDevices,
	minutesAgo,
} from 'dash-chat-mock';
import type { AuthGroupMember, ChatId, GroupAction } from 'dash-chat-stores';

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

export function individual(person: Person): AuthGroupMember {
	return { Individual: person.deviceId };
}

/** My device, nobody having set it up yet. */
export function emptyBackend(): MockBackend {
	return new MockBackend(ME, [...CONTACTS, EVE]);
}

/** My device with my profile, my contacts with a few messages each, and Eve's
 * contact request. */
export function demoBackend(): MockBackend {
	const backend = emptyBackend();
	const me = ME.deviceId;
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
		backend.deviceGroupOperation(
			{
				type: 'AddContact',
				payload: {
					agent_id: contact.agentId,
					direct_chat_topic_id: chatIdForDevices(me, contact.deviceId),
				},
			},
			minutesAgo(90 - i),
		);
	});

	const aliceChat = chatIdForDevices(me, ALICE.deviceId);
	const alice = ALICE.deviceId;
	backend.textMessage(
		alice,
		aliceChat,
		'Hey! Have you tried the new encrypted messaging?',
		minutesAgo(30),
	);
	backend.textMessage(
		me,
		aliceChat,
		'Yes! The p2p sync is working great.',
		minutesAgo(28),
	);
	backend.textMessage(
		alice,
		aliceChat,
		'I love that it works offline too',
		minutesAgo(25),
	);
	backend.textMessage(
		me,
		aliceChat,
		'Absolutely. No servers needed!',
		minutesAgo(20),
	);
	backend.textMessage(
		alice,
		aliceChat,
		'See you at the meetup tomorrow?',
		minutesAgo(5),
	);

	const bobChat = chatIdForDevices(me, BOB.deviceId);
	backend.textMessage(
		BOB.deviceId,
		bobChat,
		'Check out this article on E2EE',
		minutesAgo(60),
	);
	backend.textMessage(
		me,
		bobChat,
		'Thanks, will read it later!',
		minutesAgo(55),
	);

	backend.textMessage(
		CAROL.deviceId,
		chatIdForDevices(me, CAROL.deviceId),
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
	const group = (author: Person, action: GroupAction, minutes: number) =>
		backend.groupOperation(GROUP_CHAT_ID, author, action, minutesAgo(minutes));
	group(
		ME,
		{
			Create: {
				initial_members: [
					[individual(ME), null],
					[individual(ALICE), null],
					[individual(BOB), null],
				],
			},
		},
		50,
	);
	group(ME, { Add: { member: individual(CAROL), access: null } }, 40);
	group(ME, { Promote: { member: individual(ALICE), access: null } }, 30);
	group(BOB, { Remove: { member: individual(BOB) } }, 20);
	group(ME, { Demote: { member: individual(ALICE), access: null } }, 15);
	group(ME, { Remove: { member: individual(CAROL) } }, 10);
	backend.describeGroup(
		GROUP_CHAT_ID,
		'Hiking club',
		[ME, ALICE, DAVE],
		[ME],
		minutesAgo(49),
	);
	return backend;
}
