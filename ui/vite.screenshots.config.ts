import { markParaglideMessages } from 'i18n-screenshots/paraglide';
import { mergeConfig } from 'vite';
import { defineConfig } from 'vitest/config';

import appConfig from './vite.config.ts';

/** The app as the translation screenshots are taken of it: every English
 * message carries the invisible marker of its key, and whether the report
 * action is built is up to the page (`reportingUnavailable` in the mock
 * backend's world). */
export default defineConfig(async env =>
	mergeConfig(await appConfig(env), {
		define: {
			'import.meta.env.VITE_SENTRY_ENABLED':
				'(globalThis.__reportingIsUnavailable !== true)',
		},
		plugins: [markParaglideMessages()],
	}),
);
