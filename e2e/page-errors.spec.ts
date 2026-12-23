import { test, expect } from "@playwright/test";

// The app still looks fine after a hydration mismatch (React re-renders it) or
// a Monaco worker that won't load (it falls back to the main thread), so the
// other specs pass through both. The browser's error events are what show them.
test("the app loads without uncaught errors and Monaco gets its web worker", async ({ page }) => {
  const problems: string[] = [];
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("console", (message) => {
    if (message.text().includes("Could not create web worker")) problems.push(message.text());
  });

  // The seeded request opens with the code snippet panel, which mounts Monaco.
  const worker = page.waitForEvent("worker");
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Import" })).toBeVisible({ timeout: 15_000 });
  await worker;
  await expect(page.locator(".monaco-editor").first()).toBeVisible({ timeout: 15_000 });
  // A worker that fails to load reports it asynchronously, after creation.
  await page.waitForTimeout(1_500);

  expect(problems).toEqual([]);
});
