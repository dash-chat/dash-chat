import type { MessagesContext } from '$lib/messages/messages-context';
import { m } from '$lib/paraglide/messages.js';
import { showToast } from '$lib/utils/toasts';
import type { Message } from 'dash-chat-queries';

/** Toggles my emoji reaction on the message, showing a toast on failure. */
export async function toggleReaction(
	store: MessagesContext,
	message: Message,
	emoji: string,
) {
	try {
		await store.toggleReaction(message, emoji);
	} catch (e) {
		console.error('Failed to toggle reaction', e);
		showToast(m.errorUnexpected(), 'unexpected', e);
	}
}
