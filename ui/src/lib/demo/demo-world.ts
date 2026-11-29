import {
	FakeBackend,
	type Me,
	chatIdForDevices,
	deviceGroupOperation,
	minutesAgo,
	profileOperation,
	textMessage,
} from 'dash-chat-mock';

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

/** My device, nobody having set it up yet. */
export function demoBackend(): FakeBackend {
	return new FakeBackend(ME, [...CONTACTS, EVE]);
}

/** Write to `backend` my profile, my contacts with a few messages each, and
 * Eve's contact request. */
export function seedDemoData(backend: FakeBackend): void {
	const me = ME.deviceId;
	profileOperation(
		backend,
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
		profileOperation(
			backend,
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
		deviceGroupOperation(
			backend,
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
	textMessage(
		backend,
		alice,
		aliceChat,
		'Hey! Have you tried the new encrypted messaging?',
		minutesAgo(30),
	);
	textMessage(
		backend,
		me,
		aliceChat,
		'Yes! The p2p sync is working great.',
		minutesAgo(28),
	);
	textMessage(
		backend,
		alice,
		aliceChat,
		'I love that it works offline too',
		minutesAgo(25),
	);
	textMessage(
		backend,
		me,
		aliceChat,
		'Absolutely. No servers needed!',
		minutesAgo(20),
	);
	textMessage(
		backend,
		alice,
		aliceChat,
		'See you at the meetup tomorrow?',
		minutesAgo(5),
	);

	const bobChat = chatIdForDevices(me, BOB.deviceId);
	textMessage(
		backend,
		BOB.deviceId,
		bobChat,
		'Check out this article on E2EE',
		minutesAgo(60),
	);
	textMessage(
		backend,
		me,
		bobChat,
		'Thanks, will read it later!',
		minutesAgo(55),
	);

	textMessage(
		backend,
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
}
