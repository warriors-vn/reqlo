import { defineConfig, devices } from "@playwright/test";
import { FIXTURE_PORT } from "./e2e/fixture";

// `npm run test:e2e:node` runs the same specs against the production Node build
// (what the Docker image serves). Bundled workers and the prerendered shell only
// exist there, so the dev server can't catch them breaking. It uses its own port
// so a running dev server is never mistaken for it.
const nodeBuild = process.env.REQLO_E2E_TARGET === "node";
const APP_ORIGIN = nodeBuild ? "http://localhost:8090" : "http://localhost:8080";

// A smoke suite, not a full E2E pass — three flows the unit and component
// test layers structurally can't see: wiring across the real app shell
// (Sidebar → command palette → Workspace → ResponseViewer), driven by a
// real dev server and a real browser.
export default defineConfig({
  testDir: "./e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: process.env.CI ? 1 : undefined,
  reporter: process.env.CI ? "github" : "list",
  // Each spec does 1-2 real HTTP round trips on top of app navigation. Those
  // now go to the local fixture server rather than a third-party API, but the
  // budget stays generous: this is a real UI smoke suite driving a dev server
  // through a real browser, not a fast unit test.
  timeout: 60_000,
  use: {
    baseURL: APP_ORIGIN,
    trace: "retain-on-failure",
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
    },
  ],
  webServer: [
    {
      command: nodeBuild ? "npm run build:node && PORT=8090 npm start" : "npm run dev",
      url: APP_ORIGIN,
      reuseExistingServer: !process.env.CI,
      // A cold CI runner (fresh npm ci, no Vite dep-optimization cache) booting
      // a dev server for a Monaco/quickjs-heavy app can take a while before its
      // first compile — 60s was cutting it close.
      timeout: 120_000,
    },
    {
      // The target the specs actually send to. See e2e/fixture.ts — the suite
      // used to assert on live responses from a public API, which made it fail
      // whenever that API was slow, rate-limiting, or unreachable.
      command: `node e2e/fixture-server.mjs`,
      env: { REQLO_E2E_FIXTURE_PORT: String(FIXTURE_PORT) },
      url: `http://127.0.0.1:${FIXTURE_PORT}/health`,
      reuseExistingServer: !process.env.CI,
      timeout: 15_000,
    },
  ],
});
