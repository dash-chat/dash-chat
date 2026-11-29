set working-directory := '..'

# regenerate paraglide message exports from source translation files
paraglide:
    pnpm --filter ui paraglide

# The scenes are the scenes.ts files next to the routes, run by Playwright,
# which what follows the recipe's name is passed to: --ui to watch them play,
# --debug to step through one. Where Chrome is not installed where Playwright
# looks for it, a chromium on the PATH is used, or CHROME_BIN; SCENES=a,b takes
# only those scenes.
#
# take the screenshots translators see, one per scene, failing when a source string has none
screenshots *playwright_args:
    pnpm exec playwright test --config scripts/i18n-screenshots {{playwright_args}}

# Uploads them attached to the strings each one shows, as the token in
# WEBLATE_TOKEN: it syncs what it just took, and only when it took every scene.
#
# take the screenshots and upload them to Weblate
sync-screenshots:
    pnpm exec playwright test --config scripts/i18n-screenshots/sync.config.ts
