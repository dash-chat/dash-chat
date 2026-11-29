import type { Page } from '@playwright/test';
import {
	type FakeBackend,
	type Person,
	chatIdForDevices,
	chatOperation,
	minutesAgo,
	profileOperation,
} from 'dash-chat-mock';
import {
	type AuthGroupMember,
	type ChatId,
	type DeviceId,
	type GroupAction,
	type Hash,
} from 'dash-chat-stores';

import { ALICE, BOB, CAROL, DAVE, ME } from '../demo/demo-world';

export {
	ALICE,
	BOB,
	CAROL,
	CONTACTS,
	DAVE,
	EVE,
	ME,
	seedDemoData,
} from '../demo/demo-world';
export { TINY_PNG_BYTES } from '../../../tests/fixtures';

export function directChatId(contact: { deviceId: DeviceId }): ChatId {
	return chatIdForDevices(ME.deviceId, contact.deviceId);
}

export function directChatPath(contact: { deviceId: DeviceId }): string {
	return `/direct-chats/${directChatId(contact)}`;
}

export const STRANGER = { agentId: '09'.repeat(32), deviceId: '19'.repeat(32) };

/** Stage `files` in the composer the way a paste does. */
export async function pasteIntoComposer(
	page: Page,
	files: { name: string; mimeType: string; bytes?: number[]; size?: number }[],
): Promise<void> {
	await page.getByTestId('message-input-textarea').first().waitFor();
	await page.evaluate(pasted => window.__test.pasteFiles(pasted), files);
}

/** Write to `backend` nothing but my own profile, as right after onboarding. */
export function onlyMyProfile(backend: FakeBackend): void {
	profileOperation(backend, ME, {
		name: 'You',
		surname: undefined,
		avatar: undefined,
		about: undefined,
	});
}

/** Make this a build with nowhere to send error reports to. */
export async function reportingIsUnavailable(page: Page): Promise<void> {
	await page.addInitScript(() =>
		Object.assign(globalThis, { __reportingIsUnavailable: true }),
	);
}

const MISSING_MEDIA = '/missing-media';

/** Have photos, files and voice notes fail to load. */
export async function mediaIsMissing(page: Page): Promise<void> {
	await page.addInitScript(
		url => Object.assign(globalThis, { __previewMediaUrl: url }),
		MISSING_MEDIA,
	);
	await page.route(`**${MISSING_MEDIA}`, route =>
		route.fulfill({ status: 404 }),
	);
}

export const GROUP_CHAT_ID: ChatId = 'ee'.repeat(32);
export const GROUP_CHAT_PATH = `/group-chat/${GROUP_CHAT_ID}`;

export function individual(person: Person): AuthGroupMember {
	return { Individual: person.deviceId };
}

/** Write to `backend` a group-control operation as `author`: creating the
 * demo group, adding or removing a member, promoting or demoting one. */
export function groupOperation(
	backend: FakeBackend,
	author: Person,
	action: GroupAction,
	timestamp: number,
): Hash {
	return backend.write(author.deviceId, GROUP_CHAT_ID, undefined, timestamp, {
		group_id: GROUP_CHAT_ID,
		action,
		dependencies: [],
	});
}

/** Name the demo group in `backend` and say who is in it now. */
export function describeGroup(
	backend: FakeBackend,
	name: string,
	members: Person[],
	admins: Person[],
	timestamp: number,
): void {
	chatOperation(
		backend,
		admins[0].deviceId,
		GROUP_CHAT_ID,
		{
			type: 'GroupInfo',
			payload: { name, description: undefined, image: undefined },
		},
		timestamp,
	);
	backend.setGroupMembers(
		GROUP_CHAT_ID,
		members.map(member => ({
			agentId: member.agentId,
			deviceIds: [member.deviceId],
			isAdmin: admins.includes(member),
		})),
	);
}

/** Write to `backend` the demo group, which I created and run: Alice and Bob
 * from the start, Carol added and removed, Alice promoted and demoted, Bob
 * gone of his own accord. */
export function groupIAdminister(backend: FakeBackend): void {
	groupOperation(
		backend,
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
		minutesAgo(50),
	);
	groupOperation(
		backend,
		ME,
		{ Add: { member: individual(CAROL), access: null } },
		minutesAgo(40),
	);
	groupOperation(
		backend,
		ME,
		{ Promote: { member: individual(ALICE), access: null } },
		minutesAgo(30),
	);
	groupOperation(
		backend,
		BOB,
		{ Remove: { member: individual(BOB) } },
		minutesAgo(20),
	);
	groupOperation(
		backend,
		ME,
		{ Demote: { member: individual(ALICE), access: null } },
		minutesAgo(15),
	);
	groupOperation(
		backend,
		ME,
		{ Remove: { member: individual(CAROL) } },
		minutesAgo(10),
	);
	describeGroup(
		backend,
		'Hiking club',
		[ME, ALICE, DAVE],
		[ME],
		minutesAgo(49),
	);
}
