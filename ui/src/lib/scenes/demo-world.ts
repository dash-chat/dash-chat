import type { Page } from '@playwright/test';
import { chatIdForDevices } from 'dash-chat-mock';
import type { ChatId, DeviceId } from 'dash-chat-stores';

import { GROUP_CHAT_ID, ME } from '../demo/demo-world';

export {
	ALICE,
	BOB,
	CAROL,
	CONTACTS,
	DAVE,
	EVE,
	GROUP_CHAT_ID,
	ME,
	backendWithMyGroup,
	backendWithOnlyMyProfile,
	demoBackend,
	emptyBackend,
	individual,
} from '../demo/demo-world';
export { TINY_PNG_BYTES } from '../../../tests/fixtures';

export function directChatId(contact: { deviceId: DeviceId }): ChatId {
	return chatIdForDevices(ME.deviceId, contact.deviceId);
}

export function directChatPath(contact: { deviceId: DeviceId }): string {
	return `/direct-chats/${directChatId(contact)}`;
}

export const GROUP_CHAT_PATH = `/group-chat/${GROUP_CHAT_ID}`;

export const STRANGER = { agentId: '09'.repeat(32), deviceId: '19'.repeat(32) };

/** Stage `files` in the composer the way a paste does. */
export async function pasteIntoComposer(
	page: Page,
	files: { name: string; mimeType: string; bytes?: number[]; size?: number }[],
): Promise<void> {
	await page.getByTestId('message-input-textarea').first().waitFor();
	await page.evaluate(pasted => window.__test.pasteFiles(pasted), files);
}
