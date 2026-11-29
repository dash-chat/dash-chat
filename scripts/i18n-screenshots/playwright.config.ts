import { defineConfig } from '@playwright/test';
import { existsSync } from 'node:fs';
import path from 'node:path';

const PREVIEW = 'http://localhost:4173';

// SCENES=a,b takes only those, to work on them without the rest.
const only = (process.env.SCENES ?? '')
	.split(',')
	.map(name => name.trim())
	.filter(name => name !== '');

/** The browser to take the screenshots in where Playwright would not find the
 * machine's Chrome: CHROME_BIN, or a Chromium on the PATH, as on NixOS. */
function browserExecutable(): string | undefined {
	if (process.env.CHROME_BIN !== undefined) return process.env.CHROME_BIN;
	return (process.env.PATH ?? '')
		.split(path.delimiter)
		.map(dir => path.join(dir, 'chromium'))
		.find(candidate => existsSync(candidate));
}

const executablePath = browserExecutable();

export default defineConfig({
	testDir: '../../ui/src/routes',
	testMatch: '**/scenes.ts',
	outputDir: '../../.dbs/translation-screenshots-traces',
	fullyParallel: true,
	// Each run takes the screenshots anew: there is nothing to compare them to.
	updateSnapshots: 'all',
	snapshotPathTemplate: '../../.dbs/translation-screenshots/{arg}{ext}',
	expect: { timeout: 15_000, toHaveScreenshot: { scale: 'device' } },
	grep: only.length > 0 ? new RegExp(`(^| )(${only.join('|')})$`) : undefined,
	reporter: [['list'], ['./reporter.ts']],
	use: {
		baseURL: PREVIEW,
		...(executablePath === undefined
			? { channel: 'chrome' }
			: { launchOptions: { executablePath } }),
		trace: 'retain-on-failure',
	},
	// The preview, built of messages carrying their keys.
	webServer: {
		command: [
			'pnpm -F dash-chat-stores build',
			'pnpm -F ui exec vite build --config vite.screenshots.config.ts',
			'pnpm -F ui exec vite preview --port 4173 --strictPort',
		].join(' && '),
		url: PREVIEW,
		timeout: 300_000,
	},
});
