import type ReverseScrollPage from '$lib/components/ReverseScrollPage.svelte';
import { scrollToMessage } from '$lib/components/messages/message-helpers';
import { inDays } from '$lib/messages/days';
import { useDeviceId } from '$lib/stores/my-device-id';
import {
	createInfiniteQuery,
	createQueries,
	createQuery,
	useQueryClient,
} from '@tanstack/svelte-query';
import {
	type MessageId,
	type OtherEvent,
	type TimelineEntry,
	deliveryMarkersQuery,
	forgetOlderPages,
	listenToChatEvents,
	readMarkersQuery,
	timelineQuery,
	timelineRows,
} from 'dash-chat-queries';
import { type ChatId, type Hash, opReferenceKey } from 'dash-chat-stores';
import { onDestroy, tick, untrack } from 'svelte';
import type { Action } from 'svelte/action';

const RENDER_WAIT_MS = 2_000;

interface ChatTimelineSources<Other> {
	chatId: ChatId;
	/** What the chat shows among its messages, by the hash its timeline entry
	 * goes by. `undefined` while it loads. */
	otherEvents: () => Record<Hash, OtherEvent<Other>> | undefined;
	scrollPage: () => ReturnType<typeof ReverseScrollPage> | undefined;
	/** The element the messages are rendered under. */
	messagesRoot: () => HTMLElement | undefined;
}

/** The timeline of a chat from the query cache, kept current while the
 * component that calls this, as it initialises, is mounted: its loaded pages
 * as they are displayed, and the ways to load more of them. */
export function useChatTimeline<Other>(sources: ChatTimelineSources<Other>) {
	const { chatId } = sources;
	const queryClient = useQueryClient();
	const myDeviceId = useDeviceId();

	const stopListening = listenToChatEvents(queryClient, chatId);
	onDestroy(() => {
		stopListening();
		forgetOlderPages(queryClient, chatId);
	});

	const timeline = createInfiniteQuery(() => timelineQuery(chatId));
	const deliveryMarkers = createQuery(() =>
		deliveryMarkersQuery(chatId, myDeviceId),
	);
	const readMarkers = createQuery(() => readMarkersQuery(chatId));
	const loaded = createQueries(() =>
		timelineRows(chatId, timeline.data ?? [], {
			otherEvents: sources.otherEvents() ?? {},
			me: myDeviceId,
			deliveryMarkers: deliveryMarkers.data,
			readMarkers: readMarkers.data,
		}),
	);

	/** Whether the loaded pages hold all that is unread of the authors they
	 * show a message of: each one's marker is among them. */
	function unreadAreAmong(entries: TimelineEntry[]): boolean {
		const loadedKeys = new Set(
			entries.flatMap(entry =>
				entry.kind === 'message' ? [opReferenceKey(entry.id)] : [],
			),
		);
		const shownAuthors = new Set(
			loaded.rows.flatMap(row =>
				row.kind === 'message' ? [row.message.author] : [],
			),
		);
		return (readMarkers.data ?? []).every(
			({ author, upTo }) =>
				!shownAuthors.has(author) || loadedKeys.has(opReferenceKey(upTo)),
		);
	}

	// A chat is first shown with its unread messages loaded: the divider that
	// counts them stays above the one it was first drawn over.
	let unreadAreLoaded = $state(false);
	$effect(() => {
		// The pages of an earlier visit are shown while they are read again.
		const stillReading =
			timeline.data === undefined ||
			timeline.isFetching ||
			loaded.pending ||
			readMarkers.data === undefined ||
			readMarkers.isFetching;
		if (unreadAreLoaded || stillReading) return;
		if (unreadAreAmong(timeline.data ?? []) || !timeline.hasNextPage) {
			unreadAreLoaded = true;
		} else if (!timeline.isFetchingNextPage) {
			timeline.fetchNextPage();
		}
	});

	const days = $derived.by(() => {
		const loading =
			timeline.data === undefined ||
			sources.otherEvents() === undefined ||
			!unreadAreLoaded;
		return loading ? undefined : inDays(loaded.rows);
	});

	const unreadCount = $derived(
		loaded.rows.filter(row => row.kind === 'message' && row.unread === true)
			.length,
	);

	const oldestShownRow = $derived(days?.[0]?.blocks[0]?.[0]?.key);

	$effect.pre(() => {
		if (oldestShownRow === undefined) return;
		untrack(sources.scrollPage)?.expectGrowthAtTop();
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

	async function loadPagesUntil(
		reached: (entries: TimelineEntry[]) => boolean,
	): Promise<void> {
		let loaded = { data: timeline.data, hasNextPage: timeline.hasNextPage };
		while (!reached(loaded.data ?? []) && loaded.hasNextPage) {
			loaded = await timeline.fetchNextPage();
		}
	}

	/** A loaded page's messages are read, and then shown, some time after the
	 * page is. */
	async function scrollOnceRendered(key: string): Promise<void> {
		const deadline = Date.now() + RENDER_WAIT_MS;
		const rendered = () =>
			sources.messagesRoot()?.querySelector(`[data-message-id="${key}"]`);
		while (!rendered() && Date.now() < deadline) {
			await new Promise(resolve => requestAnimationFrame(resolve));
		}
		await tick();
		scrollToMessage(sources.messagesRoot(), key);
	}

	return {
		get days() {
			return days;
		},
		get error() {
			return timeline.error;
		},
		/** How many of the loaded messages I have yet to read. */
		get unreadCount() {
			return unreadCount;
		},
		/** Whether to offer loading older pages. Not before the list is shown:
		 * whatever would ask for them is in view on an empty list. */
		get hasOlderPages() {
			return days !== undefined && timeline.hasNextPage;
		},
		/** Changes when older rows come to be shown. */
		get oldestShownRow() {
			return oldestShownRow;
		},
		/** For an element above the messages: loads the next older page when
		 * it comes near view. */
		fetchOlderPageWhenSeen,
		/** Scroll to the message `id`, loading the pages up to it if it is
		 * older than the loaded ones. */
		async showMessage(id: MessageId): Promise<void> {
			const key = opReferenceKey(id);
			await loadPagesUntil(entries =>
				entries.some(
					entry => entry.kind === 'message' && opReferenceKey(entry.id) === key,
				),
			);
			await scrollOnceRendered(key);
		},
	};
}
