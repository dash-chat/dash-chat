import { defineConfig } from '@playwright/test';

import base from './playwright.config.ts';

export default defineConfig(base, {
	reporter: [['list'], ['./reporter.ts', { sync: true }]],
});
