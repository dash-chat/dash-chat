<script lang="ts">
	import { type Message, isLive } from 'dash-chat-queries';
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { slide } from 'svelte/transition';
	import { m } from '$lib/paraglide/messages.js';
	import { mdiClose } from '@mdi/js';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { mediaBundleToAttachment } from 'dash-chat-stores';
	import IconButton from '$lib/components/IconButton.svelte';
	import QuoteFrame from '$lib/components/messages/QuoteFrame.svelte';

	let {
		message,
		authorName,
		onCancel,
	}: {
		message: Message;
		/** Display name of the author being replied to. */
		authorName: string;
		onCancel: () => void;
	} = $props();

	const body = $derived(isLive(message) ? message : null);
	const media = $derived(mediaBundleToAttachment(body?.media));
	const preview = $derived(
		body?.text ||
			(media?.kind === 'photos'
				? m.photo()
				: media?.kind === 'file'
					? media.file.name
					: media?.kind === 'voice_note'
						? m.voiceMessage()
						: ''),
	);
</script>

<div
	class="row items-center px-1.5 pt-1.5 text-sm"
	data-testid="composer-reply-banner"
	transition:slide={{ duration: 200 }}
>
	<QuoteFrame composer>
		<span class="row min-w-0 flex-1 items-center gap-2 ps-2 py-2">
			<span class="column min-w-0 flex-1 leading-tight">
				<span class="truncate font-semibold">
					{authorName}
				</span>
				<span class="quiet truncate" data-testid="composer-reply-preview">
					{preview}
				</span>
			</span>
		</span>
		<IconButton
			label={m.cancel()}
			testid="composer-cancel-reply"
			onClick={onCancel}
			class="!h-8 !w-8 shrink-0 self-start"
		>
			<wa-icon class="text-xl" src={wrapPathInSvg(mdiClose)}></wa-icon>
		</IconButton>
	</QuoteFrame>
</div>
