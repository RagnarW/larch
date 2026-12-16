import { defineConfig, devices } from '@playwright/test';

// Chromium only. smoke: the UI on a stored timeline, served by the larch binary (the spec starts its own server).
// live: the UI on live servers over scenario repositories (tests/scenarios).
export default defineConfig({
  outputDir: '../target/playwright',
  reporter: 'list',
  timeout: 120_000,
  projects: [
    { name: 'smoke', testDir: 'e2e', use: { ...devices['Desktop Chrome'] } },
    { name: 'live', testDir: 'e2e-live', use: { ...devices['Desktop Chrome'] } },
  ],
});
