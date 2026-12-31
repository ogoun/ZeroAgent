import {defineConfig} from '@playwright/test';

// Each test launches a fresh bfg process. Keep its automatic release poll
// off GitHub so the suite cannot exhaust the user's unauthenticated API quota.
process.env.ZA_NO_UPDATE_CHECK='1';

export default defineConfig({
  use: {
    actionTimeout: 5000,
    launchOptions: {executablePath:process.env.BFG_TEST_CHROMIUM,
      args:process.env.BFG_TEST_CPU ? ['--disable-gpu'] : []},
    locale:'ru-RU'
  }
});
