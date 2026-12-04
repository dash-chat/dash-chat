import type { Page } from '@playwright/test';
import type { Person } from 'dash-chat-mock';

import { GROUP_CHAT_ID, directChatId } from '../demo/demo-world';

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
	directChatId,
	emptyBackend,
} from '../demo/demo-world';
export { TINY_PNG_BYTES } from '../../../tests/fixtures';

export function directChatPath(contact: Person): string {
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
