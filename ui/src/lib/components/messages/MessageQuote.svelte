<script lang="ts">
	import { createQuery } from '@tanstack/svelte-query';
	import {
		type MessageId,
		type ReplyTo,
		isLive,
		messageQuery,
		versionQuery,
	} from 'dash-chat-queries';
	import {
		type MessageReply,
		mediaBundleToAttachment,
		opReferenceKey,
	} from 'dash-chat-stores';
	import { getMessagesContext } from '$lib/messages/messages-context';
	import { useReactiveValue } from '$lib/stores/use-signal';
	import ReplyQuote from './ReplyQuote.svelte';

	let {
		replyTo,
		mine = false,
		onNavigateToMessage,
	}: {
		replyTo: ReplyTo;
		/** Whether the enclosing bubble is my own message. */
		mine?: boolean;
		onNavigateToMessage?: (id: MessageId) => void;
	} = $props();

	const { chatId, deviceNames } = getMessagesContext();
	const names = useReactiveValue(deviceNames);

	const quoted = createQuery(() => ({
		...messageQuery(chatId, replyTo.message),
		enabled: !replyTo.deletedForMe,
	}));
	const version = createQuery(() => ({
		...versionQuery(chatId, replyTo.message, replyTo.version),
		enabled: !replyTo.deletedForMe,
	}));

	/** `undefined` while what is quoted is read, and for a message the chat
	 * does not have. */
	const reply = $derived.by((): MessageReply | undefined => {
		if (replyTo.deletedForMe) return { kind: 'deleted-for-me' };
		if (!quoted.data) return undefined;
		const { author } = quoted.data;
		const shown = {
			author,
			authorName: $names?.[author],
			scrollTarget: opReferenceKey(replyTo.message),
		};
		if (!isLive(quoted.data)) return { kind: 'deleted', ...shown };
		if (!version.data) return undefined;
		return {
			kind: 'content',
			text: version.data.text,
			media: mediaBundleToAttachment(quoted.data.media),
			...shown,
		};
	});
</script>

{#if reply}
	<ReplyQuote
		{reply}
		{mine}
		onNavigate={() => onNavigateToMessage?.(replyTo.message)}
	/>
{/if}
