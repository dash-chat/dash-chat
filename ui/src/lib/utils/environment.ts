export function isTauriEnv() {
	const internals = window.__TAURI_INTERNALS__;
	// The browser preview installs a stand-in (preview-tauri.ts).
	return internals !== undefined && internals.preview !== true;
}

// iPadOS web views report a Mac user agent; only the touchscreen tells them
// apart, as Macs report no touch points.
const isIpadWithMacUserAgent =
	/Macintosh/i.test(navigator.userAgent) && navigator.maxTouchPoints > 0;

export const isIos =
	/iPhone|iPad|iPod/i.test(navigator.userAgent) || isIpadWithMacUserAgent;
export const isMac = !isIos && /Macintosh|Mac OS X/i.test(navigator.userAgent);
export const isAndroid = /Android/i.test(navigator.userAgent);

export const isMobile = isIos || isAndroid;
