import type { Action } from 'svelte/action';

/**
 * Scroll a container to its end whenever it gets shorter, which is what the
 * keyboard coming up does to it, so the fields that close a form stay in view.
 */
export const scrollToEndAboveKeyboard: Action<HTMLElement> = node => {
	let height = node.clientHeight;
	const observer = new ResizeObserver(() => {
		if (node.clientHeight < height)
			node.scrollTo({ top: node.scrollHeight, behavior: 'smooth' });
		height = node.clientHeight;
	});
	observer.observe(node);
	return { destroy: () => observer.disconnect() };
};
