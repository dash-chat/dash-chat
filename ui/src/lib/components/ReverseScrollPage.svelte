<!--
	A Konsta `<Page>` with a built-in column-reverse chat scroll container.

	Usage:
	  <ReverseScrollPage data-testid="...">
	    {#snippet navbar()}
	      <Navbar transparent />
	    {/snippet}
	    ...messages and overlays...
	  </ReverseScrollPage>
-->
<script lang="ts" module>
	/** Distance from the bottom (in px) below which we consider the user
	 * "at the bottom" of the chat — controls when the scroll-to-bottom
	 * button hides and when self-sends snap back to the bottom. */
	export const SCROLL_BOTTOM_THRESHOLD = 200;
</script>

<script lang="ts">
	import { Page } from 'konsta/svelte';
	import type { Snippet } from 'svelte';
	import type { HTMLAttributes } from 'svelte/elements';
	import { watcher } from 'signalium';
	import { insetTarget } from 'tauri-plugin-virtual-keyboard';
	import { findNavbarBg } from '$lib/utils/konsta';
	import { safeAreaInsets } from '$lib/utils/safe-area';
	import { renderAboveKeyboard } from '$lib/utils/virtual-keyboard/render-above-keyboard';

	interface PageColors {
		bgIos?: string;
		bgMaterial?: string;
	}

	interface Props extends HTMLAttributes<HTMLDivElement> {
		component?: string;
		colors?: PageColors;
		ios?: boolean;
		material?: boolean;
		isAtBottom?: boolean;
		navbar?: Snippet;
		children?: Snippet;
	}

	let {
		component,
		colors,
		ios,
		material,
		isAtBottom = $bindable(true),
		navbar,
		children,
		...scrollProps
	}: Props = $props();

	let el: HTMLDivElement | null = $state(null);
	let innerEl: HTMLDivElement | null = $state(null);
	let suppressCompensateUntil = 0;
	let releaseSuppress: (() => void) | null = null;

	export function scrollToBottom(animate = true) {
		if (!el) return;
		const node = el;
		// Suppress scroll compensation for the duration of this scroll: the
		// caller wants the view to land at the bottom, not stay anchored to
		// older messages while the smooth animation runs. Release the gate as
		// soon as `scrollend` fires so a peer message arriving right after the
		// animation completes doesn't slide visibly within the 1s window. The
		// timeout is a fallback for cases where `scrollend` never fires (e.g.
		// already at the bottom so scrollTo is a no-op, or older WebKit).
		releaseSuppress?.();
		suppressCompensateUntil = performance.now() + 1000;

		let timeoutId: ReturnType<typeof setTimeout>;
		const release = () => {
			if (releaseSuppress !== release) return;
			releaseSuppress = null;
			clearTimeout(timeoutId);
			node.removeEventListener('scrollend', release);
			suppressCompensateUntil = 0;
		};
		releaseSuppress = release;
		node.addEventListener('scrollend', release, { once: true });
		timeoutId = setTimeout(release, 1000);

		node.scrollTo({ top: 0, behavior: animate ? 'smooth' : 'auto' });
	}

	const pageProps: Record<string, unknown> = $derived({
		component,
		colors,
		ios,
		material,
	});

	$effect(() => {
		const node = el;
		if (!node) return;
		const inner = innerEl;
		if (!inner) return;

		const pageEl = node.parentElement;
		if (!pageEl) return;

		let navbarBgEl: HTMLElement | null = null;
		let observedNavbar: HTMLElement | null = null;
		const navbarResizeObserver = new ResizeObserver(() => {
			if (observedNavbar) {
				node.style.setProperty(
					'--chat-navbar-height',
					`${observedNavbar.offsetHeight}px`,
				);
			}
		});

		const syncNavbar = () => {
			const navEl = pageEl.querySelector('.k-navbar') as HTMLElement | null;
			if (navEl !== observedNavbar) {
				if (observedNavbar) navbarResizeObserver.unobserve(observedNavbar);
				observedNavbar = navEl;
				if (navEl) {
					navbarResizeObserver.observe(navEl);
					node.style.setProperty(
						'--chat-navbar-height',
						`${navEl.offsetHeight}px`,
					);
				}
			}
			navbarBgEl = null;
		};

		const updateNavbar = () => {
			// iOS theme: the chat pages give the navbar an always-opaque bar, so
			// it must not fade out at the top of the scroll range.
			if (node.closest('.k-ios')) return;
			// Re-query if the cached element was removed (e.g. the Navbar got
			// swapped via {#if}{:else}, like toggling search mode in/out).
			if (!navbarBgEl || !navbarBgEl.isConnected) {
				navbarBgEl = findNavbarBg(pageEl);
			}
			if (!navbarBgEl) return;

			// In column-reverse, scrollTop=0 is the visual bottom — the latest
			// message sits right under the navbar, so the bg should be opaque to
			// keep them visually separated. At the top of the scroll range the
			// inner div's navbar-height padding is all that sits behind the
			// navbar, so nothing shows through and the bg fades out to blend with
			// the welcome surface.
			// WebKit uses negative scrollTop in column-reverse; abs() normalises.
			//
			// Keyboard animations make DOM geometry lie (the show reflow is
			// deferred to the end of the glide), so compute against the viewport
			// height the layout is heading to. The reserved bottom space is
			// max(inset, safe-area) — the keyboard and the home indicator are
			// alternatives, not additions — so the shrink is the delta between
			// those maxima; against the raw inset it overshoots by the safe area
			// and the bg flips when the glide settles. inner's rect height stands
			// in for scrollHeight — equal whenever content overflows, and
			// translation transforms don't affect it.
			const appliedInset =
				parseFloat(
					document.documentElement.style.getPropertyValue(
						'--keyboard-inset-height',
					),
				) || 0;
			const safeBottom = safeAreaInsets().bottom;
			const clientHeight =
				node.clientHeight +
				Math.max(appliedInset, safeBottom) -
				Math.max(insetTarget.value, safeBottom);
			const maxScroll = Math.max(
				inner.getBoundingClientRect().height - clientHeight,
				0,
			);
			navbarBgEl.style.opacity =
				maxScroll - Math.abs(node.scrollTop) > 10 ? '1' : '0';
		};

		// Coalesce mutation-driven updates to one per frame.
		let frame = 0;
		const scheduleUpdate = () => {
			if (frame) return;
			frame = requestAnimationFrame(() => {
				frame = 0;
				syncNavbar();
				updateNavbar();
			});
		};

		const updateIsAtBottom = () => {
			// WebKit uses negative scrollTop in column-reverse; abs() normalises.
			isAtBottom = Math.abs(node.scrollTop) < SCROLL_BOTTOM_THRESHOLD;
		};

		// Float shadow of node.scrollTop so successive compensations don't
		// accumulate the browser's per-set rounding error (WKWebView snaps
		// scrollTop to an integer; over N rapid incoming messages each loses
		// up to ~0.5px and the user sees a 1px-ish drift). We do the math in
		// floats and only the final write to node.scrollTop is rounded by the
		// browser; the next compensation builds on the precise float, not the
		// rounded readback.
		let desiredScrollTop = node.scrollTop;

		const onScroll = () => {
			// If the actual scrollTop diverged from our tracked float by more
			// than the rounding margin, treat it as a user scroll and re-sync.
			// Content that shrinks under an offset at the top makes the browser
			// pull the offset in. That is no user scroll: compensateScroll takes
			// the same shrink off the offset it tracked.
			const maxScroll = node.scrollHeight - node.clientHeight;
			const pulledIn =
				Math.abs(desiredScrollTop) > maxScroll + 1 &&
				Math.abs(node.scrollTop) >= maxScroll - 1;
			if (!pulledIn && Math.abs(node.scrollTop - desiredScrollTop) > 1) {
				desiredScrollTop = node.scrollTop;
			}
			updateIsAtBottom();
			updateNavbar();
			scheduleReanchor();
		};
		node.addEventListener('scroll', onScroll);

		updateIsAtBottom();

		// When the user is scrolled up, a height change below what they read
		// moves it on screen and one above it does not (the inner div's bottom
		// is pinned and overflow-anchor is off). So compensation follows the
		// element in the middle of the view, by how far its top is from the
		// content's bottom, which the keyboard's glide transform leaves alone.
		// Its ancestors that fit in the view stand in when a re-render replaces
		// it; a taller one starts above the view and would count changes there.
		interface ScrollAnchor {
			element: Element;
			fromBottom: number;
		}
		let anchors: ScrollAnchor[] = [];
		const distanceFromBottom = (element: Element) =>
			inner.getBoundingClientRect().bottom -
			element.getBoundingClientRect().top;
		const captureAnchors = () => {
			const view = node.getBoundingClientRect();
			const innerBottom = inner.getBoundingClientRect().bottom;
			let element = document.elementFromPoint(
				view.left + view.width / 2,
				view.top + view.height / 2,
			);
			// An overlay outside the content hides it from the lookup: the
			// anchors from before it opened still hold.
			if (!element || element === inner || !inner.contains(element)) return;
			let captured: ScrollAnchor[] = [];
			while (element && element !== inner) {
				const rect = element.getBoundingClientRect();
				const { position, display } = getComputedStyle(element);
				if (position === 'fixed') {
					// A message's popover and what is in it stay put on screen.
					captured = [];
				} else if (display !== 'contents' && rect.height <= view.height) {
					// A `display: contents` wrapper has no box that could move.
					captured.push({ element, fromBottom: innerBottom - rect.top });
				}
				element = element.parentElement;
			}
			anchors = captured;
		};
		// Compensates before taking new anchors: they would drop a shift the
		// observers below never saw, such as a row settling its height.
		let anchorFrame = 0;
		const scheduleReanchor = () => {
			if (anchorFrame !== 0) return;
			anchorFrame = requestAnimationFrame(() => {
				anchorFrame = 0;
				compensateScroll();
			});
		};
		captureAnchors();

		// Run the correction synchronously in the MutationObserver microtask
		// (not in a ResizeObserver) so it lands before the render phase. A
		// render-phase fix would mean the rAF scheduled here reads the new
		// layout with the old scrollTop and paints once uncompensated — visible
		// as a small scroll flicker before the view resets. Reading rects
		// inside the MO forces the post-mutation layout while the rAF and any
		// paint are still pending.
		let prevInnerHeight = inner.getBoundingClientRect().height;
		const contentShift = () => {
			const newInnerHeight = inner.getBoundingClientRect().height;
			const growth = newInnerHeight - prevInnerHeight;
			prevInnerHeight = newInnerHeight;
			const anchor = anchors.find(({ element }) => element.isConnected);
			// With no anchor left, the whole change is taken as one below the
			// view, so that a height that comes and goes cancels out.
			if (!anchor) return growth;
			return distanceFromBottom(anchor.element) - anchor.fromBottom;
		};
		const compensateScroll = () => {
			const delta = contentShift();
			if (
				Math.abs(delta) > 0.01 &&
				performance.now() >= suppressCompensateUntil &&
				Math.abs(desiredScrollTop) >= SCROLL_BOTTOM_THRESHOLD
			) {
				// In a column-reverse container, WebKit reports scrollTop as
				// negative when the user has scrolled up from the visual bottom,
				// while Chromium reports it as positive. abs(scrollTop) is the
				// distance from the bottom in either engine. To keep the anchor
				// in place, that distance changes by `delta` in whichever sign
				// convention applies — the threshold check above guarantees
				// scrollTop is non-zero here, so Math.sign returns ±1.
				desiredScrollTop =
					Math.sign(desiredScrollTop) *
					Math.max(Math.abs(desiredScrollTop) + delta, 0);
				node.scrollTop = desiredScrollTop;
			}
			captureAnchors();
		};

		// Inner growth doesn't just need scroll compensation — when content
		// grows past the viewport for the first time, maxScroll jumps from 0
		// to >0 and the Material navbar bg should switch from transparent
		// (welcome card) to opaque. Without this, the navbar stays
		// transparent until the next user-driven scroll event re-runs
		// updateNavbar.
		const onInnerChange = () => {
			compensateScroll();
			updateNavbar();
		};

		// Run scroll compensation off mutations inside the scroll content only.
		// Scoping subtree:true to the inner div avoids forcing layout (via
		// getBoundingClientRect inside compensateScroll) on every unrelated
		// mutation under .k-page — search-input keystrokes, sheet/dialog
		// open-close, navbar text updates, etc.
		const innerObserver = new MutationObserver(onInnerChange);
		innerObserver.observe(inner, { childList: true, subtree: true });

		// Backup: a ResizeObserver on the inner div catches any size change the
		// MutationObserver missed (e.g. async-loaded web component content like
		// <wa-relative-time> resolving its rendered text after the initial
		// bubble paint). RO fires in the same render phase, before paint, so
		// it still pre-empts the visible flicker. If the MO already
		// compensated, prevInnerHeight is up to date and this RO call is a
		// no-op.
		const innerResizeObserver = new ResizeObserver(onInnerChange);
		innerResizeObserver.observe(inner);

		// Watch only the direct children of the page for navbar swaps (e.g.
		// when search mode toggles in/out the active <Navbar> element is
		// replaced). subtree:false means typing in the navbar's search input
		// or any other deep mutation doesn't wake this observer up.
		const pageObserver = new MutationObserver(scheduleUpdate);
		pageObserver.observe(pageEl, { childList: true, subtree: false });

		// Re-evaluate when the node shrinks/grows (e.g. the layout's
		// --keyboard-inset-height padding squeezing it while the keyboard opens) —
		// clientHeight changes shift maxScroll, so the opacity formula needs to
		// re-run even when scrollTop itself didn't move.
		const resizeObserver = new ResizeObserver(scheduleUpdate);
		resizeObserver.observe(node);

		// The inset target flips at intent time (willShow/willHide), before any
		// reflow — re-running the opacity here is what makes the navbar track
		// the glide from its first frame on both show and hide. The fn must
		// RETURN the value: signalium only notifies listeners when the watched
		// computation's result changes, so a void fn never fires.
		const insetWatcher = watcher(() => insetTarget.value);
		const unsubscribeInset = insetWatcher.addListener(updateNavbar);

		syncNavbar();
		updateNavbar();

		return () => {
			unsubscribeInset();
			if (frame) cancelAnimationFrame(frame);
			if (anchorFrame !== 0) cancelAnimationFrame(anchorFrame);
			innerObserver.disconnect();
			pageObserver.disconnect();
			navbarResizeObserver.disconnect();
			resizeObserver.disconnect();
			innerResizeObserver.disconnect();
			node.removeEventListener('scroll', onScroll);
		};
	});
</script>

<Page {...pageProps} class="reverse-scroll-host">
	{@render navbar?.()}
	<!--
		overflow-anchor: none — disables browser scroll anchoring. WebKit
		otherwise re-pins the scroll position to the visual bottom whenever new
		content is appended in a column-reverse container, even when the user has
		scrolled up to read older messages.
	-->
	<div
		bind:this={el}
		class="absolute inset-0 flex flex-col-reverse overflow-y-auto"
		style="overflow-anchor: none"
		{...scrollProps}
	>
		<div style="flex: 1 0 auto"></div>
		<div
			bind:this={innerEl}
			use:renderAboveKeyboard
			style="flex: 0 0 auto; padding-top: var(--chat-navbar-height, 0px);"
		>
			{@render children?.()}
		</div>
	</div>
</Page>

<style>
	/*
		Konsta's `.k-page` is `absolute overflow-auto` by default. We use it
		as a positioning context for our absolute scroll element + sibling
		navbar, but we don't want it to scroll itself.
	*/
	:global(.reverse-scroll-host) {
		overflow: hidden;
	}
</style>
