import { defineConfig, devices } from '@playwright/test';

// Chromium only. smoke: the UI on a stored timeline, served by the larch binary (the spec starts its own server).
// live: the UI on live servers over scenario repositories (tests/scenarios).
export default defineConfig({
  outputDir: '../target/playwright',
  reporter: 'list',
  timeout: 120_000,
  // A run that is stuck (for example a worker blocked on a child process) ends and fails, so CI never waits for hours.
  globalTimeout: 10 * 60_000,
  // On a shared CI runner each test starts a server and a browser: one at a time, and one retry for a slow start.
  workers: process.env.CI ? 1 : undefined,
  retries: process.env.CI ? 1 : 0,
  projects: [
    { name: 'smoke', testDir: 'e2e', use: { ...devices['Desktop Chrome'] } },
    { name: 'live', testDir: 'e2e-live', use: { ...devices['Desktop Chrome'] } },
  ],
});
