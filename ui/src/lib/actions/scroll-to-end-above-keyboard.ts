import { useSignal } from '$lib/stores/use-signal';
import type { Action } from 'svelte/action';
import { keyboard } from 'tauri-plugin-virtual-keyboard';

/**
 * Scroll a container to its end whenever the keyboard comes up, so the fields
 * that close a form stay in view above it.
 */
export const scrollToEndAboveKeyboard: Action<HTMLElement> = node => ({
	destroy: useSignal(() => keyboard.height.value).subscribe(height => {
		if (height === 0) return;
		requestAnimationFrame(() =>
			node.scrollTo({ top: node.scrollHeight, behavior: 'smooth' }),
		);
	}),
});
