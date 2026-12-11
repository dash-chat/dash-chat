import type { ChatSummary } from 'dash-chat-stores';

export function chatHref(summary: ChatSummary): string {
	return summary.type === 'GroupChat'
		? `/group-chat/${summary.chatId}`
		: `/direct-chats/${summary.peerDeviceId}`;
}
