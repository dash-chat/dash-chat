<script lang="ts">
	import '@awesome.me/webawesome/dist/components/icon/icon.js';
	import { m } from '$lib/paraglide/messages.js';

	import {
		useReactivePromise,
		useReactivePromises,
		useReactiveValue,
	} from '$lib/stores/use-signal';
	import { getContext, onMount } from 'svelte';
	import {
		messageNearestTo,
		searchMessages,
		type MessageId,
	} from 'dash-chat-queries';
	import { useChatTimeline } from '$lib/messages/chat-timeline.svelte';
	import { provideMessagesContext } from '$lib/messages/messages-context';
	import { goto } from '$app/navigation';
	import {
		fullName,
		type ChatsStore,
		type ContactRequest,
		type ContactsStore,
		type DeviceId,
		type DirectChatEvent,
		type Hash,
		type Profile,
		opReferenceKey,
	} from 'dash-chat-stores';
	import { createReadMessagesTracker } from '$lib/actions/track-read-messages';
	import type { AddContactError } from 'dash-chat-stores';
	import { wrapPathInSvg } from '$lib/utils/icon';
	import {
		mdiAccountQuestion,
		mdiAccountGroup,
		mdiChevronRight,
		mdiClose,
		mdiMagnify,
	} from '@mdi/js';
	import {
		Navbar,
		NavbarBackLink,
		Button,
		Dialog,
		DialogButton,
		useTheme,
		Link,
	} from 'konsta/svelte';
	import ReverseScrollPage from '$lib/components/ReverseScrollPage.svelte';
	import DayTag from '$lib/components/DayTag.svelte';
	import SafetyTipsSheet from '$lib/components/SafetyTipsSheet.svelte';
	import PeerProfileSheet from '$lib/components/PeerProfileSheet.svelte';
	import ProfileNamesSheet from '$lib/components/ProfileNamesSheet.svelte';
	import { page } from '$app/state';
	import { showToast } from '$lib/utils/toasts';
	import type { Action } from 'svelte/action';
	import MessageComposer from '$lib/components/messages/composer/MessageComposer.svelte';
	import BlockContactDialog from '$lib/components/contacts/block/BlockContactDialog.svelte';
	import UnblockContactDialog from '$lib/components/contacts/block/UnblockContactDialog.svelte';
	import ReportContactDialog from '$lib/components/contacts/report/ReportContactDialog.svelte';
	import BlockedActionsBar from '$lib/components/contacts/block/BlockedActionsBar.svelte';
	import ScrollToBottomButton from '$lib/components/messages/ScrollToBottomButton.svelte';
	import { navbarSticky } from '$lib/actions/navbar-sticky';
	import { isWideScreen } from '$lib/stores/screen.svelte';
	import { isMobile } from '$lib/utils/environment';
	import PeerAvatar from '$lib/components/profiles/PeerAvatar.svelte';
	import AvatarWithName from '$lib/components/profiles/AvatarWithName.svelte';
	import PeerActiveOverP2p from '$lib/components/connection/PeerActiveOverP2p.svelte';
	import ErrorPlaceholder from '$lib/components/ErrorPlaceholder.svelte';
	import MessageFromMe from '$lib/components/messages/MessageFromMe.svelte';
	import MessageFromOthers from '$lib/components/messages/MessageFromOthers.svelte';
	import ReportMessage from '$lib/components/messages/ReportMessage.svelte';
	import SystemMessage from '$lib/components/messages/SystemMessage.svelte';
	import {
		endsDeliveryStatusRun,
		rowsInBlocks,
		messagePosition,
		withoutMessages,
	} from '$lib/components/messages/message-helpers';
	import { createUnreadDividerTracker } from '$lib/actions/unread-divider';
	import { useDeviceId } from '$lib/stores/my-device-id';
	import Divider from '$lib/components/Divider.svelte';
	import SearchNavBar from '$lib/components/direct-chats/bottom-bar/SearchNavBar.svelte';
	import ContactRequestBar from '$lib/components/direct-chats/bottom-bar/ContactRequestBar.svelte';
	import RequestMessagesDisclosure from '$lib/components/direct-chats/RequestMessagesDisclosure.svelte';
	import { renderAboveKeyboard } from '$lib/utils/virtual-keyboard/render-above-keyboard';
	let chatId = page.params.chatId!;

	const contactsStore: ContactsStore = getContext('contacts-store');

	const chatsStore: ChatsStore = getContext('chats-store');
	const store = chatsStore.directChats(chatId);
	const messages = provideMessagesContext(chatId, store.messages);

	const blocked = useReactivePromise(store.isBlocked);

	const peerAgentId = useReactiveValue(store.peerAgentId);

	const readTracker = createReadMessagesTracker(messages.markMessagesAsRead);
	const readMessageOnObserve = readTracker.observe;

	const myDeviceId = useReactivePromise(contactsStore.myDeviceId);
	const peerProfile = useReactivePromise(store.peerProfile);
	const peerName = useReactivePromise(store.peerName);
	const contactRequest = useReactivePromise(store.contactRequest);
	const awaitingAcceptance = useReactiveValue(store.awaitingAcceptance);
	const messageListData = useReactivePromises(() => [
		store.messages.readOnly(),
	]);

	type OtherEvent = Exclude<DirectChatEvent, { kind: 'message' }>;

	// The store builds the chat's report and block bubbles only as part of
	// its own list of the chat's events.
	const storeEvents = useReactiveValue(store.groupedEvents);

	function otherEvent(hash: Hash, event: OtherEvent) {
		const at =
			event.kind === 'report' ? event.report.timestamp : event.event.timestamp;
		return [hash, { event, at }] as const;
	}

	const otherEvents = $derived(
		$storeEvents &&
			Object.fromEntries(
				$storeEvents
					.flatMap(day => day.eventsGroups)
					.flat()
					.flatMap(([hash, event]) =>
						event.kind === 'message' ? [] : [otherEvent(hash, event)],
					),
			),
	);

	async function acceptContactRequest(contactRequest: ContactRequest) {
		try {
			await contactsStore.client.acceptContact(contactRequest.agentId);
			showToast(m.contactAccepted());
		} catch (e) {
			console.error(e);
			const error = e as AddContactError;
			switch (error.kind) {
				case 'ProfileNotCreated':
					showToast(m.errorAddContactProfileRequired(), 'error');
					break;
				case 'InitializeTopic':
				case 'AuthorOperation':
				case 'CreateQrCode':
				case 'CreateDirectChat':
				case 'StoreContact':
					showToast(m.errorAddContact(), 'error');
					break;
				default:
					showToast(m.errorUnexpected(), 'unexpected', e);
			}
		}
	}

	let composer: ReturnType<typeof MessageComposer> | undefined = $state();
	let requestMessagesRevealed = $state(false);
	let showSecurityTips = $state(false);
	let showPeerProfile = $state(false);
	let showAcceptDialog = $state(false);
	let showBlockDialog = $state(false);
	let showReportDialog = $state(false);
	let profileNamesSheetOpen = $state(false);
	// Initial value reserves space for the bottom bar before bind:clientHeight
	// has measured it, so the latest message doesn't flash under the input on
	// first paint. Re-measured after mount.
	let bottomBarHeight: number = $state(60);
	let isAtBottom = $state(true);

	const unreadDividerTracker = createUnreadDividerTracker();

	// Search state
	let searchMode = $state(page.url.searchParams.has('search'));
	let searchQuery = $state('');
	let currentMatchIndex = $state(0);
	let matches: MessageId[] = $state([]);

	const focusOnMount: Action = node => {
		node.focus();
	};

	let reverseScrollPage: ReturnType<typeof ReverseScrollPage> | undefined =
		$state();
	let parentDivEl: HTMLDivElement | null = $state(null);

	const timeline = useChatTimeline({
		chatId,
		otherEvents: () => otherEvents,
		scrollPage: () => reverseScrollPage,
		messagesRoot: () => parentDivEl ?? undefined,
	});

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

	onMount(() => {
		if (page.url.searchParams.has('search')) {
			goto(`/direct-chats/${chatId}`, { replaceState: true, keepFocus: true });
		}
	});

	const SEARCH_DEBOUNCE_MS = 200;

	function showMatches(found: MessageId[]) {
		matches = found;
		// A search opens on its newest match.
		currentMatchIndex = Math.max(found.length - 1, 0);
		scrollToMatch();
	}

	$effect(() => {
		const text = searchMode ? searchQuery.trim() : '';
		if (text === '') {
			matches = [];
			return;
		}
		let superseded = false;
		const debounce = setTimeout(() => {
			searchMessages(chatId, text).then(found => {
				if (!superseded) showMatches(found);
			});
		}, SEARCH_DEBOUNCE_MS);
		return () => {
			superseded = true;
			clearTimeout(debounce);
		};
	});

	function scrollToMatch() {
		const match = matches[currentMatchIndex];
		if (match !== undefined) timeline.showMessage(match);
	}

	function deviceDisplayName(
		deviceId: DeviceId,
		myDeviceId: DeviceId,
		profile: Profile | undefined,
	): string {
		if (deviceId === myDeviceId) return m.you();
		return profile ? fullName(profile) : m.unknownSender();
	}

	function goToPreviousMatch() {
		if (matches.length === 0) return;
		currentMatchIndex =
			(currentMatchIndex - 1 + matches.length) % matches.length;
		scrollToMatch();
	}

	function goToNextMatch() {
		if (matches.length === 0) return;
		currentMatchIndex = (currentMatchIndex + 1) % matches.length;
		scrollToMatch();
	}

	function closeSearch() {
		searchMode = false;
		searchQuery = '';
		currentMatchIndex = 0;
	}

	async function jumpToDate(dateStr: string) {
		const nearest = await messageNearestTo(chatId, new Date(dateStr).getTime());
		if (nearest !== null) await timeline.showMessage(nearest);
	}

	const theme = $derived(useTheme());
</script>

<div
	bind:this={parentDivEl}
	class="chat-page absolute inset-0"
	data-testid="direct-chat-page"
>
	{#await $myDeviceId then myDeviceId}
		{#await $peerProfile then profile}
			{#await $contactRequest then contactRequest}
				<ReverseScrollPage
					bind:this={reverseScrollPage}
					bind:isAtBottom
					data-testid="direct-chat-scroll"
				>
					{#snippet navbar()}
						{#if searchMode}
							<Navbar
								transparent={true}
								bgClass={theme === 'ios' ? 'bg-page-surface' : ''}
								titleClass="opacity1 w-full min-w-0"
								leftClass="shrink-0"
								centerTitle={false}
							>
								{#snippet left()}
									<NavbarBackLink onClick={closeSearch} />
								{/snippet}
								{#snippet title()}
									<div class="flex items-center gap-2">
										<wa-icon class="quiet" src={wrapPathInSvg(mdiMagnify)}
										></wa-icon>
										<input
											type="text"
											class="w-full border-none bg-transparent text-base outline-none"
											placeholder={m.searchMessages()}
											bind:value={searchQuery}
											use:focusOnMount
											data-testid="direct-chat-search-input"
										/>
									</div>
								{/snippet}
							</Navbar>
						{:else}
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
											data-testid="direct-chat-back"
										/>
									{/if}
								{/snippet}
								{#snippet title()}
									<Link
										class="flex w-full min-w-0 items-center justify-start ps-0"
										href={`/direct-chats/${chatId}/chat-settings`}
										data-testid="direct-chat-settings-link"
									>
										{#if profile}
											{#await $blocked then isBlocked}
												<AvatarWithName
													{profile}
													blocked={isBlocked}
													nameTestId="direct-chat-peer-name"
												>
													{#snippet subtitle()}
														<PeerActiveOverP2p {chatId} />
													{/snippet}
												</AvatarWithName>
											{/await}
										{:else}
											{#await $peerName then peerName}
												<span
													class="flex w-full min-w-0 flex-row items-center gap-4"
												>
													<span class="shrink-0">
														<PeerAvatar size="2.25rem" />
													</span>
													<span
														class="flex-1 min-w-0 truncate {peerName
															? ''
															: 'quiet'}"
														data-testid="direct-chat-peer-name"
													>
														{peerName || m.waitingForProfile()}
													</span>
												</span>
											{/await}
										{/if}
									</Link>
								{/snippet}
							</Navbar>
						{/if}
					{/snippet}

					{#await $messageListData then [readOnly]}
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
							{@const requestMessageCount =
								contactRequest !== undefined
									? messageGroupsInDays
											.flatMap(day => day.blocks)
											.flat()
											.filter(row => row.kind === 'message').length
									: 0}
							{@const visibleGroupsInDays =
								contactRequest === undefined || requestMessagesRevealed
									? messageGroupsInDays
									: withoutMessages(messageGroupsInDays)}
							<div
								class="column"
								style={`padding-bottom: ${bottomBarHeight}px`}
							>
								<div
									class="row justify-center mt-10 mb-4 px-4"
									data-testid="direct-chat-peer-header"
								>
									<div
										class="outline-card max-w-[min(20rem,100%)]"
										style="border-radius: 2rem;"
									>
										<div
											class="column items-center gap-2 -mt-5 px-6 pb-5 text-center"
										>
											{#if profile}
												<Link
													class="column gap-2 items-center max-w-full"
													colors={{
														textIos: 'text-black dark:text-white',
														textMaterial: 'text-black dark:text-white',
													}}
													onclick={() => (showPeerProfile = true)}
												>
													<PeerAvatar
														{profile}
														size={80}
														testId="direct-chat-peer-avatar"
													/>
													<div class="flex items-center gap-1 max-w-full">
														<span
															class="text-xl font-semibold break-words text-center min-w-0"
															>{fullName(profile)}</span
														>
														<wa-icon
															class="small-icon quiet shrink-0"
															src={wrapPathInSvg(mdiChevronRight)}
														></wa-icon>
													</div>
												</Link>
											{:else}
												<div class="column gap-2 items-center">
													<PeerAvatar
														size={80}
														testId="direct-chat-peer-avatar"
													/>
													{#await $peerName then peerName}
														<span
															class="text-xl {peerName
																? 'font-semibold'
																: 'quiet'}"
														>
															{peerName || m.waitingForProfile()}
														</span>
													{/await}
												</div>
											{/if}
											<div
												class="flex flex-col items-center gap-2 text-sm text-gray-700 dark:text-gray-300"
											>
												<Button
													rounded
													tonal
													small
													inline
													class="gap-1.5 !bg-[#EEDBD4] !text-[#9E5A45] dark:!bg-[#2D1E18] dark:!text-[#D39E8D]"
													data-testid="direct-chat-name-not-verified"
													onClick={() => (profileNamesSheetOpen = true)}
												>
													<wa-icon
														class="small-icon"
														src={wrapPathInSvg(mdiAccountQuestion)}
													></wa-icon>
													{m.nameNotVerified()}
												</Button>
												<div class="flex items-center justify-center gap-2">
													<wa-icon
														class="small-icon"
														src={wrapPathInSvg(mdiAccountGroup)}
													></wa-icon>
													<span>{m.noGroupsInCommon()}</span>
												</div>
											</div>
											{#if contactRequest}
												<div class="row pt-1 justify-center">
													<Button
														rounded
														tonal
														small
														data-testid="direct-chat-security-tips"
														onClick={() => (showSecurityTips = true)}
													>
														{m.securityTips()}
													</Button>
												</div>
											{/if}
										</div>
									</div>
								</div>

								{#if timeline.hasOlderPages}
									{#key timeline.oldestShownRow}
										<div use:timeline.fetchOlderPageWhenSeen></div>
									{/key}
								{/if}

								{#if requestMessageCount > 0}
									<RequestMessagesDisclosure
										count={requestMessageCount}
										bind:revealed={requestMessagesRevealed}
									/>
								{/if}

								<div
									class="swipe-clip-boundary column my-2 gap-1 px-4"
									data-testid="direct-chat-messages"
								>
									{#each visibleGroupsInDays as messageGroupsInDay (messageGroupsInDay.day.valueOf())}
										<div use:navbarSticky class="self-center z-[15]">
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
															data-testid="direct-chat-unread-divider"
														>
															{m.unreadMessages({
																count: unreadDivider.count,
															})}
														</div>
													{/if}
													{#if row.kind === 'other'}
														{#if row.event.kind === 'report'}
															<ReportMessage />
														{:else}
															<SystemMessage event={row.event.event} />
														{/if}
													{:else}
														{@const message = row.message}
														{@const position = messagePosition(
															messageGroup.length,
															i,
														)}
														{#if myDeviceId == message.author}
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
																	searchQuery={searchMode ? searchQuery : ''}
																	onEdit={() => composer?.editMessage(message)}
																	onReply={() =>
																		composer?.replyToMessage(
																			message,
																			deviceDisplayName(
																				message.author,
																				myDeviceId,
																				profile,
																			),
																		)}
																	onNavigateToMessage={timeline.showMessage}
																/>
															</div>
														{:else}
															<div
																class="w-full"
																data-message-id={row.key}
																use:readMessageOnObserve={contactRequest !==
																	undefined || !row.unread
																	? null
																	: message.id}
															>
																<MessageFromOthers
																	{message}
																	{position}
																	{myDeviceId}
																	{readOnly}
																	searchQuery={searchMode ? searchQuery : ''}
																	sender={profile}
																	onReply={() =>
																		composer?.replyToMessage(
																			message,
																			deviceDisplayName(
																				message.author,
																				myDeviceId,
																				profile,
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
								</div>
							</div>
						{/if}
					{:catch error}
						<ErrorPlaceholder message={m.errorUnexpected()} {error} />
					{/await}
				</ReverseScrollPage>

				{#if contactRequest}
					<Dialog
						opened={showAcceptDialog}
						onBackdropClick={() => (showAcceptDialog = false)}
						title={m.acceptRequestTitle()}
					>
						<span>{m.acceptRequestDescription()}</span>
						{#snippet buttons()}
							<DialogButton onClick={() => (showAcceptDialog = false)}>
								{m.cancel()}
							</DialogButton>
							<DialogButton
								data-testid="direct-chat-accept-confirm"
								onClick={() => {
									showAcceptDialog = false;
									acceptContactRequest(contactRequest);
								}}
							>
								{m.accept()}
							</DialogButton>
						{/snippet}
					</Dialog>
				{/if}

				{#if $peerAgentId}
					{#await $blocked then isBlocked}
						{#if isBlocked}
							<UnblockContactDialog
								bind:opened={showBlockDialog}
								agentId={$peerAgentId}
								name={profile ? fullName(profile) : ''}
							/>
						{:else}
							<BlockContactDialog
								bind:opened={showBlockDialog}
								agentId={$peerAgentId}
								name={profile ? fullName(profile) : ''}
							/>
						{/if}
					{/await}

					<ReportContactDialog
						bind:opened={showReportDialog}
						agentId={$peerAgentId}
						name={profile ? fullName(profile) : ''}
						onDone={() => goto('/')}
					/>
				{/if}

				<SafetyTipsSheet
					opened={showSecurityTips}
					onClose={() => (showSecurityTips = false)}
				/>

				<PeerProfileSheet
					opened={showPeerProfile}
					onClose={() => (showPeerProfile = false)}
					{profile}
				/>

				<ProfileNamesSheet
					opened={profileNamesSheetOpen}
					onClose={() => (profileNamesSheetOpen = false)}
				/>

				{#if !isAtBottom}
					<div
						class="absolute end-4"
						style={`bottom: ${bottomBarHeight + 8}px`}
					>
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
						{#await $blocked then isBlocked}
							{@const showComposer =
								!searchMode && !isBlocked && !contactRequest}
							{#if showComposer}
								<div class={theme === 'ios' ? 'pb-safe' : ''}>
									<MessageComposer
										bind:this={composer}
										store={messages}
										destinationName={profile ? fullName(profile) : undefined}
										attachmentsDisabled={$awaitingAcceptance === true}
										onSent={onMessageSent}
									/>
								</div>
							{:else}
								<div
									use:renderAboveKeyboard
									class={theme === 'ios' ? 'bg-page-surface pb-safe' : ''}
								>
									<div class="mx-4">
										<Divider />
									</div>
									{#if searchMode}
										<SearchNavBar
											current={currentMatchIndex + 1}
											total={matches.length}
											hasQuery={searchQuery !== ''}
											onPrevious={goToPreviousMatch}
											onNext={goToNextMatch}
											onJumpToDate={jumpToDate}
										/>
									{:else if isBlocked}
										<BlockedActionsBar
											name={profile ? fullName(profile) : ''}
											onUnblock={() => (showBlockDialog = true)}
										/>
									{:else if contactRequest}
										<ContactRequestBar
											name={contactRequest.profile.name}
											onBlock={() => (showBlockDialog = true)}
											onReport={() => (showReportDialog = true)}
											onAccept={() => (showAcceptDialog = true)}
										/>
									{/if}
								</div>
							{/if}
						{/await}
					</div>
				</div>
			{/await}
		{/await}
	{/await}
</div>
