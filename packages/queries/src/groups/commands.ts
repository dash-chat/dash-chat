import type { ChatId, GroupInfo } from 'dash-chat-stores';

import { invokeAfterSetup } from '../invoke-after-setup';

/** `null` for a group nobody has named yet. */
export function getGroupInfo(chatId: ChatId): Promise<GroupInfo | null> {
	return invokeAfterSetup('get_group_info', { chatId });
}

export function setGroupInfo(chatId: ChatId, info: GroupInfo): Promise<void> {
	return invokeAfterSetup('set_group_info', { chatId, info });
}
