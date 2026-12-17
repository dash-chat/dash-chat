<script lang="ts">
	import '@awesome.me/webawesome/dist/components/icon/icon.js';

	import {
		useReactivePromise,
		useReactivePromises,
		useReactiveValue,
	} from '$lib/stores/use-signal';
	import { getContext } from 'svelte';
	import type { Action } from 'svelte/action';
	import { goto } from '$app/navigation';
	import {
		fullName,
		type ChatsStore,
		type DeviceId,
		opReferenceKey,
		type GroupMemberWithProfile,
	} from 'dash-chat-stores';
	import type { MessageId } from 'dash-chat-queries';
	import { useChatTimeline } from '$lib/messages/chat-timeline.svelte';
	import { provideMessagesContext } from '$lib/messages/messages-context';
	import { createReadMessagesTracker } from '$lib/actions/track-read-messages';
	import { Navbar, NavbarBackLink, Link, useTheme } from 'konsta/svelte';
	import { page } from '$app/state';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import { isMobile } from '$lib/utils/environment';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import { mdiAccountGroup } from '@mdi/js';
	import GroupAvatar from '$lib/components/profiles/GroupAvatar.svelte';
	import ConnectedPeersCount from '$lib/components/connection/ConnectedPeersCount.svelte';
	import DayTag from '$lib/components/DayTag.svelte';
	import ErrorPlaceholder from '$lib/components/ErrorPlaceholder.svelte';
	import MessageFromMe from '$lib/components/messages/MessageFromMe.svelte';
	import MessageFromOthers from '$lib/components/messages/MessageFromOthers.svelte';
	import SystemMessage from '$lib/components/messages/SystemMessage.svelte';
	import MessageComposer from '$lib/components/messages/composer/MessageComposer.svelte';
	import ReverseScrollPage from '$lib/components/ReverseScrollPage.svelte';
	import ScrollToBottomButton from '$lib/components/messages/ScrollToBottomButton.svelte';
	import {
		endsDeliveryStatusRun,
		messagePosition,
		rowsInBlocks,
	} from '$lib/components/messages/message-helpers';
	import { createUnreadDividerTracker } from '$lib/actions/unread-divider';
	import { useDeviceId } from '$lib/stores/my-device-id';
	import { m } from '$lib/paraglide/messages';

	let chatId = page.params.chatId!;

	const chatsStore: ChatsStore = getContext('chats-store');
	const store = chatsStore.groupChats(chatId);
	const myDeviceId = useDeviceId();

	const messages = provideMessagesContext(chatId, store.messages);

	const readTracker = createReadMessagesTracker(messages.markMessagesAsRead);
	const readMessageOnObserve = readTracker.observe;

	const info = useReactivePromise(store.info);

	const headerData = useReactivePromises(() => [
		store.info(),
		store.allMembers(),
	]);
	const messageListData = useReactivePromises(() => [
		store.allMembers(),
		store.messages.readOnly(),
	]);

	const controlEvents = useReactiveValue(store.controlEvents);

	const composerData = useReactivePromises(() => [store.me(), store.info()]);

	let bottomBarHeight: number = $state(60);
	let isAtBottom = $state(true);
	let messagesEl: HTMLDivElement | undefined = $state();

	let reverseScrollPage: ReturnType<typeof ReverseScrollPage> | undefined =
		$state();

	const timeline = useChatTimeline({
		chatId,
		otherEvents: () =>
			$controlEvents &&
			Object.fromEntries(
				Object.entries($controlEvents).map(([hash, event]) => [
					hash,
					{ event, at: event.timestamp },
				]),
			),
		scrollPage: () => reverseScrollPage,
		messagesRoot: () => messagesEl,
	});

	const unreadDividerTracker = createUnreadDividerTracker();

	let composer: ReturnType<typeof MessageComposer> | undefined = $state();

	// Scroll the message we just sent into view once its bubble mounts.
	let justSentMessageKey: string | null = $state(null);
	const scrollToBottomOnMount: Action<HTMLElement, string> = (_node, key) => {
		if (key === justSentMessageKey) {
			justSentMessageKey = null;
			setTimeout(() => reverseScrollPage?.scrollToBottom());
		}
	};

	function onMessageSent(id: MessageId) {
		const key = opReferenceKey(id);
		// The bubble renders off the message-created event, which can beat
		// sendMessage's response — if it already mounted, the action missed
		// the handshake, so scroll now.
		if (document.querySelector(`[data-message-id="${key}"]`)) {
			setTimeout(() => reverseScrollPage?.scrollToBottom());
		} else {
			justSentMessageKey = key;
		}
		unreadDividerTracker.reset();
	}

	const theme = $derived(useTheme());

	function deviceDisplayName(
		deviceId: DeviceId,
		myDeviceId: DeviceId,
		members: Record<string, GroupMemberWithProfile>,
	): string {
		if (deviceId === myDeviceId) return m.you();
		const member = Object.values(members).find(m =>
			m.deviceIds.includes(deviceId),
		);
		return member?.profile ? fullName(member.profile) : m.unknownSender();
	}
</script>

<div class="chat-page absolute inset-0" data-testid="group-chat-page">
	<ReverseScrollPage
		bind:this={reverseScrollPage}
		bind:isAtBottom
		data-testid="group-chat-scroll"
	>
		{#snippet navbar()}
			<Navbar
				transparent={true}
				bgClass={theme === 'ios' ? 'bg-page-surface' : ''}
				titleClass="opacity1 min-w-0 flex-1"
				leftClass={theme === 'ios' && !isWideScreen.value
					? 'shrink-0 me-4'
					: 'shrink-0'}
				centerTitle={false}
			>
				{#snippet left()}
					{#if !isWideScreen.value}
						<NavbarBackLink
							onClick={() => goto('/')}
							data-testid="group-chat-back"
						/>
					{/if}
				{/snippet}
				{#snippet title()}
					{#await $info then info}
						<Link
							href={`/group-chat/${chatId}/info`}
							data-testid="group-chat-info-link"
							class="flex w-full min-w-0 items-center justify-start gap-4 ps-0"
						>
							<span class="shrink-0">
								<GroupAvatar image={info.image} size="2.25rem" />
							</span>
							<span class="flex flex-1 min-w-0 flex-col">
								<span class="truncate">{info.name}</span>
								<ConnectedPeersCount {chatId} />
							</span>
						</Link>
					{/await}
				{/snippet}
			</Navbar>
		{/snippet}

		<div class="column" style={`padding-bottom: ${bottomBarHeight}px`}>
			<div class="mt-16 mb-6 px-4" data-testid="group-chat-header">
				{#await $headerData then [info, members]}
					<div class="column items-center">
						<div
							class="outline-card max-w-full"
							style="border-radius: 2rem; min-width: 250px"
						>
							<div class="column items-center gap-3 px-8 pb-6 -mt-10">
								<GroupAvatar image={info.image} size={80} />
								<span
									class="text-2xl font-semibold break-words text-center max-w-full"
									data-testid="group-chat-header-name"
								>
									{info.name}
								</span>
								<div class="flex items-center gap-1.5 quiet text-sm">
									<wa-icon
										class="small-icon"
										src={wrapPathInSvg(mdiAccountGroup)}
									></wa-icon>
									<span>
										{m.membersCount({ count: Object.keys(members).length })}
									</span>
								</div>
							</div>
						</div>
					</div>
				{/await}
			</div>

			{#if timeline.hasOlderPages}
				{#key timeline.oldestShownRow}
					<div use:timeline.fetchOlderPageWhenSeen></div>
				{/key}
			{/if}

			<div
				bind:this={messagesEl}
				class="swipe-clip-boundary column my-2 gap-1 ps-3 pe-4"
				data-testid="group-chat-messages"
			>
				{#await $messageListData then [members, readOnly]}
					{#if timeline.error}
						<ErrorPlaceholder
							message={m.errorUnexpected()}
							error={timeline.error}
						/>
					{:else if timeline.days}
						{@const messageGroupsInDays = timeline.days}
						{@const unreadDivider = unreadDividerTracker.compute(
							messageGroupsInDays,
							myDeviceId,
							isAtBottom,
						)}
						{#each messageGroupsInDays as messageGroupsInDay (messageGroupsInDay.day.valueOf())}
							<div class="self-center z-10">
								<DayTag class="quiet" day={messageGroupsInDay.day} />
							</div>

							<div class="column">
								{#each rowsInBlocks(messageGroupsInDay.blocks) as { row, block: messageGroup, indexInBlock: i } (row.key)}
									<div
										class="column"
										class:pt-[1.5px]={i > 0 && isMobile}
										class:pt-px={i > 0 && !isMobile}
										class:pt-3={i === 0 &&
											messageGroup !== messageGroupsInDay.blocks[0]}
										class:pb-[3px]={i === messageGroup.length - 1 &&
											row.kind === 'message' &&
											row.message.author !== myDeviceId}
										data-message-group={messageGroup[0].key}
									>
										{#if unreadDivider.key === row.key}
											<div
												class="unread-divider"
												data-testid="group-chat-unread-divider"
											>
												{m.unreadMessages({ count: unreadDivider.count })}
											</div>
										{/if}
										{#if row.kind === 'other'}
											<SystemMessage event={row.event} />
										{:else}
											{@const message = row.message}
											{@const position = messagePosition(
												messageGroup.length,
												i,
											)}
											{#if myDeviceId === message.author}
												<div
													class="w-full"
													data-message-id={row.key}
													use:scrollToBottomOnMount={row.key}
												>
													<MessageFromMe
														{message}
														delivery={row.delivery}
														{position}
														{myDeviceId}
														{readOnly}
														showDeliveryStatus={endsDeliveryStatusRun(
															messageGroup,
															i,
														)}
														searchQuery=""
														onEdit={() => composer?.editMessage(message)}
														onReply={() =>
															composer?.replyToMessage(
																message,
																deviceDisplayName(
																	message.author,
																	myDeviceId,
																	members,
																),
															)}
														onNavigateToMessage={timeline.showMessage}
													/>
												</div>
											{:else}
												{@const author = Object.values(members).find(m =>
													m.deviceIds.includes(message.author),
												)}
												<div
													class="w-full"
													data-message-id={row.key}
													use:readMessageOnObserve={!row.unread
														? null
														: message.id}
												>
													<MessageFromOthers
														{message}
														{position}
														{myDeviceId}
														{readOnly}
														searchQuery=""
														sender={author?.profile}
														showSenderName={position === 'first' ||
															position === 'single'}
														showAvatar
														onReply={() =>
															composer?.replyToMessage(
																message,
																deviceDisplayName(
																	message.author,
																	myDeviceId,
																	members,
																),
															)}
														onNavigateToMessage={timeline.showMessage}
													/>
												</div>
											{/if}
										{/if}
									</div>
								{/each}
							</div>
						{/each}
					{/if}
				{:catch error}
					<ErrorPlaceholder message={m.errorUnexpected()} {error} />
				{/await}
			</div>
		</div>
	</ReverseScrollPage>

	{#if !isAtBottom}
		<div class="absolute end-4" style={`bottom: ${bottomBarHeight + 8}px`}>
			<ScrollToBottomButton
				unreadCount={timeline.unreadCount}
				onClick={() => reverseScrollPage?.scrollToBottom()}
			/>
		</div>
	{/if}

	<div
		class="chat-bottom-bar absolute bottom-0 inset-x-0 z-30"
		class:bg-page-surface={theme === 'material'}
	>
		<div bind:clientHeight={bottomBarHeight}>
			{#await $composerData then [me, info]}
				{#if me.member}
					<div class={theme === 'ios' ? 'pb-safe' : ''}>
						<MessageComposer
							bind:this={composer}
							store={messages}
							destinationName={info.name}
							onSent={onMessageSent}
						/>
					</div>
				{:else}
					<div
						class="quiet px-6 py-4 text-center text-sm {theme === 'ios'
							? 'bg-page-surface pb-safe-4'
							: ''}"
						data-testid="group-chat-not-member"
					>
						{m.youAreNoLongerAMember()}
					</div>
				{/if}
			{/await}
		</div>
	</div>
</div>
