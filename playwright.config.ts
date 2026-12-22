import { defineConfig } from '@playwright/test';
export default defineConfig({
  testDir: './tests', testMatch: '**/*.ui.spec.ts', workers: 1, forbidOnly: !!process.env.CI,
  use: { baseURL: 'http://127.0.0.1:1420', browserName: 'chromium', channel: process.env.CI ? undefined : 'msedge', viewport: { width: 900, height: 650 } },
  webServer: { command: 'npm run dev:web -- --host 127.0.0.1', url: 'http://127.0.0.1:1420', reuseExistingServer: !process.env.CI },
});
