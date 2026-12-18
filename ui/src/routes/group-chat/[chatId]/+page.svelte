<script lang="ts">
	import '@awesome.me/webawesome/dist/components/icon/icon.js';

	import {
		useReactivePromise,
		useReactivePromises,
	} from '$lib/stores/use-signal';
	import { createInfiniteQuery, createQuery } from '@tanstack/svelte-query';
	import {
		type LoadedTimeline,
		groupInfoQuery,
		timelineQuery,
	} from 'dash-chat-queries';
	import { getContext, setContext, untrack } from 'svelte';
	import type { Action } from 'svelte/action';
	import { goto } from '$app/navigation';
	import {
		fullName,
		type ChatsStore,
		type ContactsStore,
		type DeviceId,
		type Hash,
		type GroupMemberWithProfile,
		type Message,
	} from 'dash-chat-stores';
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
		groupedEvents,
		messagePosition,
		scrollToMessage,
	} from '$lib/components/messages/message-helpers';
	import { createUnreadDividerTracker } from '$lib/actions/unread-divider';
	import { useDeviceId } from '$lib/stores/my-device-id';
	import { m } from '$lib/paraglide/messages';

	let chatId = page.params.chatId!;

	const contactsStore: ContactsStore = getContext('contacts-store');

	const chatsStore: ChatsStore = getContext('chats-store');
	const store = chatsStore.groupChats(chatId);
	setContext('messages-store', store.messages);

	const readTracker = createReadMessagesTracker(store.messages, useDeviceId());
	const readMessageOnObserve = readTracker.observe;

	const info = createQuery(() => groupInfoQuery(chatId));
	const readMessageHashes = useReactivePromise(
		store.messages.readMessageHashes,
	);
	const unreadCount = useReactivePromise(store.messages.unreadCount);

	const members = useReactivePromise(store.allMembers);
	const messageListData = useReactivePromises(() => [
		contactsStore.myDeviceId(),
		store.groupedEvents(),
		store.allMembers(),
		store.messages.readOnly(),
	]);
	const me = useReactivePromise(store.me);

	let bottomBarHeight: number = $state(60);
	let isAtBottom = $state(true);
	let messagesEl: HTMLDivElement | undefined = $state();

	let reverseScrollPage: ReturnType<typeof ReverseScrollPage> | undefined =
		$state();

	const timeline = createInfiniteQuery(() => timelineQuery(chatId));

	type Days = Awaited<ReturnType<typeof store.groupedEvents>>;

	/** `days` from the oldest loaded entry they show on. */
	function loadedDays(days: Days, loaded: LoadedTimeline): Days {
		if (loaded.reachesTheStart) return days;
		const shown = days.flatMap(day => day.eventsGroups).flat();
		const position = new Map(shown.map(([hash], i) => [hash, i]));
		const from =
			loaded.hashes
				.map(hash => position.get(hash))
				.find(place => place !== undefined) ?? Infinity;
		const isLoaded = (hash: Hash) => (position.get(hash) ?? -1) >= from;
		return days
			.map(day => ({
				...day,
				eventsGroups: day.eventsGroups
					.map(group => group.filter(([hash]) => isLoaded(hash)))
					.filter(group => group.length > 0),
			}))
			.filter(day => day.eventsGroups.length > 0);
	}

	$effect.pre(() => {
		if (timeline.data === undefined) return;
		untrack(() => reverseScrollPage)?.expectGrowthAtTop();
	});

	const fetchOlderPageWhenSeen: Action<HTMLElement> = node => {
		const observer = new IntersectionObserver(
			([entry]) => {
				if (entry.isIntersecting && !timeline.isFetchingNextPage) {
					timeline.fetchNextPage();
				}
			},
			{ rootMargin: '600px 0px' },
		);
		observer.observe(node);
		return { destroy: () => observer.disconnect() };
	};

	const unreadDividerTracker = createUnreadDividerTracker();

	let composer: ReturnType<typeof MessageComposer> | undefined = $state();

	// Scroll the message we just sent into view once its bubble mounts.
	let justSentMessageHash: Hash | null = $state(null);
	const scrollToBottomOnMount: Action<HTMLElement, Hash> = (_node, hash) => {
		if (hash === justSentMessageHash) {
			justSentMessageHash = null;
			setTimeout(() => reverseScrollPage?.scrollToBottom());
		}
	};

	function onMessageSent(messageHash: Hash) {
		// The bubble renders off the new-operation event, which can beat
		// sendMessage's response — if it already mounted, the action missed
		// the handshake, so scroll now.
		if (document.querySelector(`[data-message-hash="${messageHash}"]`)) {
			setTimeout(() => reverseScrollPage?.scrollToBottom());
		} else {
			justSentMessageHash = messageHash;
		}
		unreadDividerTracker.reset();
	}

	const theme = $derived(useTheme());

	function navigateToMessage(hash: Hash) {
		scrollToMessage(messagesEl, hash);
	}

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
					{#if info.isSuccess}
						<Link
							href={`/group-chat/${chatId}/info`}
							data-testid="group-chat-info-link"
							class="flex w-full min-w-0 items-center justify-start gap-4 ps-0"
						>
							<span class="shrink-0">
								<GroupAvatar image={info.data.image} size="2.25rem" />
							</span>
							<span class="flex flex-1 min-w-0 flex-col">
								<span class="truncate">{info.data.name}</span>
								<ConnectedPeersCount {chatId} />
							</span>
						</Link>
					{/if}
				{/snippet}
			</Navbar>
		{/snippet}

		<div class="column" style={`padding-bottom: ${bottomBarHeight}px`}>
			<div class="mt-16 mb-6 px-4" data-testid="group-chat-header">
				{#await $members then members}
					{#if info.isSuccess}
						<div class="column items-center">
							<div
								class="outline-card max-w-full"
								style="border-radius: 2rem; min-width: 250px"
							>
								<div class="column items-center gap-3 px-8 pb-6 -mt-10">
									<GroupAvatar image={info.data.image} size={80} />
									<span
										class="text-2xl font-semibold break-words text-center max-w-full"
										data-testid="group-chat-header-name"
									>
										{info.data.name}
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
					{/if}
				{/await}
			</div>

			<div
				bind:this={messagesEl}
				class="swipe-clip-boundary column my-2 gap-1 ps-3 pe-4"
				data-testid="group-chat-messages"
			>
				{#await $readMessageHashes then readHashes}
					{#await $messageListData then [myDeviceId, allDays, members, readOnly]}
						{#if timeline.data !== undefined}
							{@const messageGroupsInDays = loadedDays(allDays, timeline.data)}
							{#if timeline.hasNextPage}
								{#key timeline.data.hashes.length}
									<div class="-mb-1" use:fetchOlderPageWhenSeen></div>
								{/key}
							{/if}
							{@const unreadDivider = unreadDividerTracker.compute(
								messageGroupsInDays,
								readHashes,
								myDeviceId,
								isAtBottom,
							)}
							{#each messageGroupsInDays as messageGroupsInDay (messageGroupsInDay.day.valueOf())}
								<div class="self-center z-10">
									<DayTag class="quiet" day={messageGroupsInDay.day} />
								</div>

								<div class="column">
									{#each groupedEvents(messageGroupsInDay.eventsGroups) as { hash, item, group: messageGroup, indexInGroup: i } (hash)}
										<div
											class="column"
											class:pt-[1.5px]={i > 0 && isMobile}
											class:pt-px={i > 0 && !isMobile}
											class:pt-3={i === 0 &&
												messageGroup !== messageGroupsInDay.eventsGroups[0]}
											class:pb-[3px]={i === messageGroup.length - 1 &&
												item.kind !== 'control' &&
												item.message.author !== myDeviceId}
											data-message-group={messageGroup[0][0]}
										>
											{#if unreadDivider.hash === hash}
												<div
													class="unread-divider"
													data-testid="group-chat-unread-divider"
												>
													{m.unreadMessages({ count: unreadDivider.count })}
												</div>
											{/if}
											{#if item.kind === 'control'}
												<SystemMessage event={item.event} />
											{:else}
												{@const message = item.message}
												{@const position = messagePosition(
													messageGroup.length,
													i,
												)}
												{#if myDeviceId === message.author}
													<div
														class="w-full"
														data-message-hash={hash}
														use:scrollToBottomOnMount={hash}
													>
														<MessageFromMe
															{message}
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
															onNavigateToMessage={navigateToMessage}
														/>
													</div>
												{:else}
													{@const author = Object.values(members).find(m =>
														m.deviceIds.includes(message.author),
													)}
													<div
														class="w-full"
														data-message-hash={hash}
														use:readMessageOnObserve={readHashes?.has(hash)
															? null
															: hash}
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
															onNavigateToMessage={navigateToMessage}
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
				{:catch error}
					<ErrorPlaceholder message={m.errorUnexpected()} {error} />
				{/await}
			</div>
		</div>
	</ReverseScrollPage>

	{#if !isAtBottom}
		{#await $unreadCount then count}
			<div class="absolute end-4" style={`bottom: ${bottomBarHeight + 8}px`}>
				<ScrollToBottomButton
					unreadCount={count ?? 0}
					onClick={() => reverseScrollPage?.scrollToBottom()}
				/>
			</div>
		{/await}
	{/if}

	<div
		class="chat-bottom-bar absolute bottom-0 inset-x-0 z-30"
		class:bg-page-surface={theme === 'material'}
	>
		<div bind:clientHeight={bottomBarHeight}>
			{#await $me then me}
				{#if me.member && info.isSuccess}
					<div class={theme === 'ios' ? 'pb-safe' : ''}>
						<MessageComposer
							bind:this={composer}
							store={store.messages}
							destinationName={info.data.name}
							onSent={onMessageSent}
						/>
					</div>
				{:else if !me.member}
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
