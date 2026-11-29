import { field, scene } from '$lib/scenes';
import { TINY_PNG_BYTES, demoBackend } from '$lib/scenes/demo-world';
import type { Page } from '@playwright/test';

const contactUs = '/settings/help/contact-us';

/** Pick `files` as the screenshots to send with the form. */
async function pickAsScreenshots(
	page: Page,
	files: Parameters<typeof window.__test.interceptFilePickers>[0],
): Promise<void> {
	await page.evaluate(
		picked => window.__test.interceptFilePickers(picked),
		files,
	);
	await page.getByTestId('contact-us-screenshots-add').first().click();
}

async function sendFeedback(page: Page): Promise<void> {
	await page
		.getByTestId('contact-us-reason-select')
		.locator('select')
		.selectOption({ index: 1 });
	await field(page, 'contact-us-message-input').fill('The app is great');
	await page.getByTestId('contact-us-send-btn').first().click();
}

scene('contact-us', { backend: demoBackend, route: contactUs });

scene('contact-us-with-screenshots', {
	backend: demoBackend,
	route: contactUs,
	prepare: page =>
		pickAsScreenshots(page, [
			{ name: 'crash.png', mimeType: 'image/png', bytes: TINY_PNG_BYTES },
		]),
});

scene('error-feedback-unsupported-image', {
	backend: demoBackend,
	route: contactUs,
	prepare: page =>
		pickAsScreenshots(page, [
			{ name: 'notes.txt', mimeType: 'text/plain', bytes: [104, 105] },
		]),
});

scene('error-feedback-screenshot-too-large', {
	backend: demoBackend,
	route: contactUs,
	prepare: page =>
		pickAsScreenshots(page, [
			{ name: 'big.gif', mimeType: 'image/gif', size: 9 * 1024 * 1024 },
		]),
});

scene('error-feedback-too-many-screenshots', {
	backend: demoBackend,
	route: contactUs,
	prepare: page =>
		pickAsScreenshots(
			page,
			['a', 'b', 'c', 'd', 'e', 'f'].map(name => ({
				name: `${name}.png`,
				mimeType: 'image/png',
				bytes: TINY_PNG_BYTES,
			})),
		),
});

scene('contact-us-sent', {
	backend: demoBackend,
	route: contactUs,
	prepare: sendFeedback,
});

scene('contact-us-queued', {
	backend: () => {
		const backend = demoBackend();
		backend.answers('plugin:sentry-reporting|send_feedback', 'queued');
		return backend;
	},
	route: contactUs,
	prepare: sendFeedback,
});

scene('contact-us-unavailable', {
	backend: () => {
		const backend = demoBackend();
		backend.setWorld({ reportingUnavailable: true });
		return backend;
	},
	route: contactUs,
});
