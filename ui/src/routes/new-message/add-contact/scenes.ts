import { scene, untilAToastShows } from '$lib/scenes';
import { TINY_PNG_BYTES, demoBackend } from '$lib/scenes/demo-world';
import { type Page, expect } from '@playwright/test';
import type { MockBackend } from 'dash-chat-mock';

/** Put the pictures the app saves on the page, where a browser would hand
 * them to its downloads. */
async function showDownloadsOnThePage(page: Page): Promise<void> {
	await page.evaluate(() => {
		HTMLAnchorElement.prototype.click = function (this: HTMLAnchorElement) {
			const saved = document.createElement('img');
			saved.src = this.href;
			saved.style.cssText =
				'position: fixed; inset: 0; margin: auto; max-height: 100%; max-width: 100%; z-index: 100000;';
			document.body.appendChild(saved);
		};
	});
}

async function openMyOwnLink(page: Page): Promise<void> {
	const myLink = () =>
		page
			.locator('wa-qr-code')
			.first()
			.evaluate((code: HTMLElement & { value: string }) => code.value);
	await expect.poll(myLink).toBeTruthy();
	await page.evaluate(
		link => window.__test.handleDeepLink(link),
		await myLink(),
	);
}

function backendWhereAddingFailsWith(kind: string): MockBackend {
	const backend = demoBackend();
	backend.fails('add_contact', kind);
	return backend;
}

const addContact = '/new-message/add-contact';

scene('error-adding-yourself', {
	backend: () => backendWhereAddingFailsWith('CannotAddSelf'),
	route: addContact,
	prepare: openMyOwnLink,
});

scene('error-invalid-contact-link', {
	backend: () => backendWhereAddingFailsWith('InvalidContactCode'),
	route: addContact,
	prepare: openMyOwnLink,
});

scene('error-adding-contact-without-profile', {
	backend: () => backendWhereAddingFailsWith('ProfileNotCreated'),
	route: addContact,
	prepare: openMyOwnLink,
});

scene('error-adding-contact', {
	backend: () => backendWhereAddingFailsWith('StoreContact'),
	route: addContact,
	prepare: openMyOwnLink,
});

scene('new-message-add-contact', { backend: demoBackend, route: addContact });

scene('add-contact-link-sheet', {
	backend: demoBackend,
	route: addContact,
	prepare: async page => {
		await page.getByTestId('add-contact-link-btn').first().click();
	},
});

scene('add-contact-link-copied', {
	backend: demoBackend,
	route: addContact,
	prepare: async page => {
		await page.getByTestId('add-contact-link-btn').first().click();
		await page.getByTestId('qr-link-sheet-copy').first().click();
	},
});

scene('add-contact-scan', {
	backend: () => backendWhereTheCameraIs('granted'),
	route: addContact,
	prepare: async page => {
		await page.getByTestId('add-contact-scan-tab').first().click();
	},
});

scene('error-creating-contact-code', {
	backend: () => {
		const backend = demoBackend();
		backend.fails('create_contact_code');
		return backend;
	},
	route: addContact,
});

scene('error-unrecognized-link', {
	backend: demoBackend,
	route: addContact,
	prepare: async page => {
		await page.evaluate(() =>
			window.__test.handleDeepLink('https://dashchat.org/nowhere'),
		);
	},
});

scene('desktop-add-contact', {
	backend: demoBackend,
	route: addContact,
	device: 'desktop',
});

scene('error-no-qr-code-in-image', {
	backend: demoBackend,
	route: addContact,
	prepare: async page => {
		await page.getByTestId('add-contact-file-input').setInputFiles({
			name: 'blank.png',
			mimeType: 'image/png',
			buffer: Buffer.from(TINY_PNG_BYTES),
		});
		await untilAToastShows(page);
	},
});

scene('desktop-saved-qr-code-picture', {
	backend: demoBackend,
	route: addContact,
	prepare: async page => {
		await showDownloadsOnThePage(page);
		await page.getByTestId('add-contact-save-btn').first().click();
	},
	device: 'desktop',
	drawn: ['shareQrCodeSubtitle'],
});

function backendWhereTheCameraIs(
	camera: 'granted' | 'prompt' | 'denied',
): MockBackend {
	const backend = demoBackend();
	backend.answers('plugin:barcode-scanner|check_permissions', { camera });
	backend.answers('plugin:barcode-scanner|request_permissions', {
		camera: camera === 'granted' ? 'granted' : 'denied',
	});
	return backend;
}

async function openTheScanTab(page: Page): Promise<void> {
	await page.getByTestId('add-contact-scan-tab').first().click();
}

scene('scan-camera-not-allowed', {
	backend: () => backendWhereTheCameraIs('prompt'),
	route: addContact,
	prepare: openTheScanTab,
});

scene('error-camera-refused', {
	backend: () => backendWhereTheCameraIs('prompt'),
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scanner-allow-camera').first().click();
		await untilAToastShows(page);
	},
});

scene('scan-camera-allow-in-settings', {
	backend: () => backendWhereTheCameraIs('denied'),
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scanner-allow-camera').first().click();
		await page.getByTestId('permission-settings-sheet').first().waitFor();
	},
});

scene('error-scanned-unrecognized-code', {
	backend: () => {
		const backend = backendWhereTheCameraIs('granted');
		backend.answers('plugin:barcode-scanner|scan', {
			content: 'https://dashchat.org/nowhere',
		});
		return backend;
	},
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scan-error').first().waitFor();
	},
});

scene('error-scanned-own-code', {
	backend: () => {
		const backend = backendWhereTheCameraIs('granted');
		backend.answers('plugin:barcode-scanner|scan', {
			content: 'https://dashchat.org/add-contact/my-own-code',
		});
		backend.fails('add_contact', 'CannotAddSelf');
		return backend;
	},
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scan-error').first().waitFor();
	},
});

scene('error-scanned-code-unexpected', {
	backend: () => {
		const backend = backendWhereTheCameraIs('granted');
		backend.answers('plugin:barcode-scanner|scan', {
			content: 'https://dashchat.org/add-contact/some-code',
		});
		backend.fails('add_contact');
		return backend;
	},
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scan-error').first().waitFor();
	},
});

scene('error-camera-scan-failed', {
	backend: () => {
		const backend = backendWhereTheCameraIs('granted');
		backend.fails('plugin:barcode-scanner|scan');
		return backend;
	},
	route: addContact,
	prepare: async page => {
		await openTheScanTab(page);
		await page.getByTestId('qr-scanner-retry').first().waitFor();
	},
});
