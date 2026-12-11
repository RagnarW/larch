import { defineConfig, devices } from '@playwright/test';

// Chromium only. smoke: the UI on a stored timeline, served by the larch binary (the spec starts its own server).
export default defineConfig({
  outputDir: '../target/playwright',
  reporter: 'list',
  timeout: 60_000,
  projects: [
    { name: 'smoke', testDir: 'e2e', use: { ...devices['Desktop Chrome'] } },
  ],
});
