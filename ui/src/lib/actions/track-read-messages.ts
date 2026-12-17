import type { MessageId } from 'dash-chat-queries';
import { opReferenceKey } from 'dash-chat-stores';
import type { Action } from 'svelte/action';

interface TrackReadMessagesOptions {
	debounceMs?: number;
}

export interface ReadMessagesTracker {
	/** Marks the message as read once it comes into view. `null` for one that
	 * needs no marking. */
	observe: Action<HTMLElement, MessageId | null>;
	destroy(): void;
}

/** Marks the messages that come into view as read, in batches. */
export function createReadMessagesTracker(
	markAsRead: (messages: MessageId[]) => Promise<unknown>,
	options: TrackReadMessagesOptions = {},
): ReadMessagesTracker {
	const { debounceMs = 500 } = options;
	const maxRetryDelayMs = 30_000;
	const visible = new Map<string, MessageId>();
	const ids = new WeakMap<Element, MessageId>();
	let timer: ReturnType<typeof setTimeout> | undefined;
	let retryDelay = debounceMs;
	let destroyed = false;
	let flushedOnce = false;

	const flush = () => {
		if (destroyed || visible.size === 0) return;
		const batch = new Map(visible);
		visible.clear();
		markAsRead([...batch.values()])
			.then(() => {
				retryDelay = debounceMs;
			})
			.catch(err => {
				if (destroyed) return;
				console.error('marking messages read failed, re-queuing them', err);
				for (const [key, id] of batch) visible.set(key, id);
				retryDelay = Math.min(retryDelay * 2, maxRetryDelayMs);
				clearTimeout(timer);
				timer = setTimeout(flush, retryDelay);
			});
	};

	const observer = new IntersectionObserver(entries => {
		for (const entry of entries) {
			if (!entry.isIntersecting) continue;
			const id = ids.get(entry.target);
			if (id !== undefined) visible.set(opReferenceKey(id), id);
		}
		clearTimeout(timer);
		if (!flushedOnce) {
			flushedOnce = true;
			flush();
		}
		timer = setTimeout(flush, debounceMs);
	});

	// A message counts as read once its bottom edge scrolls into view
	const observe: Action<HTMLElement, MessageId | null> = (node, id) => {
		const sentinel = document.createElement('div');
		sentinel.style.height = '1px';
		sentinel.style.marginTop = '-1px';
		sentinel.style.pointerEvents = 'none';
		node.appendChild(sentinel);
		if (id !== null) {
			ids.set(sentinel, id);
			observer.observe(sentinel);
		}
		return {
			update(newId: MessageId | null) {
				if (newId === null) {
					observer.unobserve(sentinel);
					ids.delete(sentinel);
				} else if (!ids.has(sentinel)) {
					ids.set(sentinel, newId);
					observer.observe(sentinel);
				}
			},
			destroy() {
				observer.unobserve(sentinel);
				ids.delete(sentinel);
				sentinel.remove();
			},
		};
	};

	return {
		observe,
		destroy() {
			clearTimeout(timer);
			observer.disconnect();
			flush();
			destroyed = true;
		},
	};
}
