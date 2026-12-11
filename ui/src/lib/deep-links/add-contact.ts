import { goto } from '$app/navigation';
import { m } from '$lib/paraglide/messages.js';
import { addContactPending } from '$lib/stores/add-contact-pending.svelte';
import { showToast } from '$lib/utils/toasts';
import { type AddContactError, type ContactsStore } from 'dash-chat-stores';

import { buildHttpsDeepLinkUrl, extractDeepLinkParams } from './helpers';

export const path = '/add-contact/{{code}}';

export function toDeepLink(code: string): string | null {
	return buildHttpsDeepLinkUrl(path, { code });
}

export function extractCodeFromDeepLink(input: string): string | null {
	let params = extractDeepLinkParams(input, path);
	return params?.code ?? null;
}

export async function addContactFromDeepLink(
	contactsStore: ContactsStore,
	link: string,
): Promise<void> {
	const code = extractCodeFromDeepLink(link.trim());
	if (code === null) {
		showToast(m.errorAddContactInvalidLink(), 'error');
		return;
	}

	await addContactFromCode(contactsStore, code);
}

/** Add the contact behind `link` and open its chat. Throws an
 * `AddContactError`. */
export async function addContactFromLink(
	contactsStore: ContactsStore,
	link: string,
): Promise<void> {
	const code = extractCodeFromDeepLink(link.trim());
	// Not `link`: whatever QR code was scanned would end up in the logs.
	if (code === null) throw { kind: 'InvalidContactCode', message: '' };
	await addContactAndOpenChat(contactsStore, code);
}

async function addContactAndOpenChat(
	contactsStore: ContactsStore,
	code: string,
): Promise<void> {
	addContactPending.value = true;
	try {
		const peerDeviceId = await contactsStore.client.addContact(code);
		await goto(`/direct-chats/${peerDeviceId}`);
	} finally {
		addContactPending.value = false;
	}
}

// A duplicate delivery of the same code (a re-delivered deep link, a double
// tap) arrives while the first one is still being handled — drop it. A
// genuine repeat click lands after handling finished and passes through.
let inFlightCode: string | null = null;

export async function addContactFromCode(
	contactsStore: ContactsStore,
	code: string,
): Promise<void> {
	if (code === inFlightCode) return;
	inFlightCode = code;
	try {
		await addContactAndOpenChat(contactsStore, code);
	} catch (e) {
		console.error(e);
		const message = addContactErrorMessage(e as AddContactError);
		if (message === undefined) showToast(m.errorUnexpected(), 'unexpected', e);
		else showToast(message, 'error');
	} finally {
		inFlightCode = null;
	}
}

/** `undefined` for an error the user can't act on, which is theirs to report. */
export function addContactErrorMessage(
	error: AddContactError,
): string | undefined {
	switch (error.kind) {
		case 'ProfileNotCreated':
			return m.errorAddContactProfileRequired();
		case 'CannotAddSelf':
			return m.cantAddYourselfAsContact();
		case 'InvalidContactCode':
			return m.errorAddContactInvalidLink();
		case 'InitializeTopic':
		case 'AuthorOperation':
		case 'CreateQrCode':
		case 'CreateDirectChat':
		case 'StoreContact':
			return m.errorAddContact();
		default:
			return undefined;
	}
}

export function handle(
	{ code }: Record<string, string>,
	contactsStore: ContactsStore,
): Promise<void> {
	return addContactFromCode(contactsStore, code);
}
