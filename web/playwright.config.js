import {defineConfig} from '@playwright/test';

export default defineConfig({
  use: {
    actionTimeout: 5000,
    launchOptions: {executablePath:process.env.BFG_TEST_CHROMIUM,
      args:process.env.BFG_TEST_CPU ? ['--disable-gpu'] : []},
    locale:'ru-RU'
  }
});
