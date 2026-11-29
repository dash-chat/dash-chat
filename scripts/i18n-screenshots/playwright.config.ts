import { defineConfig } from '@playwright/test';

const PREVIEW = 'http://localhost:4173';

// SCENES=a,b takes only those, to work on them without the rest.
const only = (process.env.SCENES ?? '')
	.split(',')
	.map(name => name.trim())
	.filter(name => name !== '');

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
		// CHROME_BIN where the machine's Chrome is not where Playwright looks for it.
		...(process.env.CHROME_BIN === undefined
			? { channel: 'chrome' }
			: { launchOptions: { executablePath: process.env.CHROME_BIN } }),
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
