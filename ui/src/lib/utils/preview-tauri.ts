import { demoBackend, seedDemoData } from '$lib/demo/demo-world';
import { emit } from '@tauri-apps/api/event';
import { mockIPC } from '@tauri-apps/api/mocks';

const PREVIEW_PHOTO = `data:image/svg+xml,${encodeURIComponent(
	'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><defs><linearGradient id="sky" x2="0" y2="1"><stop offset="0" stop-color="#8fb8e8"/><stop offset="1" stop-color="#e8d9b8"/></linearGradient></defs><rect width="400" height="300" fill="url(#sky)"/><path d="M0 300 L120 130 L200 220 L280 100 L400 300 Z" fill="#5d7a5a"/><circle cx="320" cy="70" r="28" fill="#fff6d8"/></svg>',
)}`;

/** Give the browser preview, where there is no Tauri, a fake backend to talk
 * to: one in this page, on the demo data, unless whoever drives the page
 * holds one and has put it at `__fakeBackend`. Every photo, file and voice
 * note shows one picture, or loads from `__previewMediaUrl` where the
 * driver has set it. */
export function installPreviewTauri(): void {
	window.__TAURI_INTERNALS__ = {
		preview: true,
		convertFileSrc: () => window.__previewMediaUrl ?? PREVIEW_PHOTO,
	};
	const answer = window.__fakeBackend ?? demoBackendInThisPage();
	mockIPC(
		(command, args) =>
			// As they cross to a real backend: channels become their ids.
			answer(
				command,
				JSON.parse(JSON.stringify(args ?? {})) as Record<string, unknown>,
			),
		{ shouldMockEvents: true },
	);
}

function demoBackendInThisPage(): (
	command: string,
	args: Record<string, unknown>,
) => unknown {
	const backend = demoBackend();
	seedDemoData(backend);
	backend.outbox = {
		// Copies, as what a real backend sends is: the page must not end up
		// holding the backend's own logs.
		event: (name, payload) => void emit(name, structuredClone(payload)),
		stream: (channel, index, message) =>
			window.__TAURI_INTERNALS__?.runCallback?.(channel, { index, message }),
	};
	return (command, args) => structuredClone(backend.handle(command, args));
}
