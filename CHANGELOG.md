# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

This changelog starts at v1.5.2. For earlier releases, see the git history.
Releases before 2.0.0 are the TypeScript web app.

## [2.1.0]

Leaving Postman loses nothing, and Reqlo goes past it: Postman scripts run
as written, collections live in Git, and gRPC, MQTT, Socket.IO and SOAP
sit beside HTTP.

### Added

- **Postman scripts run as written**: `pm.test`, `pm.expect` with the chai
  chains, `pm.response`, `pm.request.headers`, every variable scope, and
  the older `postman.*`, `tests[...]` and `responseBody`. Imported Postman
  collections keep their scripts on; collection and folder scripts run
  ahead of each request's own.
- **Import a whole Postman data export**, the zip or its folder, plus
  Bruno, Hoppscotch and WSDL (one SOAP request per operation with a sample
  envelope). Files and folders can be dropped on the window.
- **Git**: keep a collection synced to a folder, then commit, pull and push
  it from the collection page, see a request's changes field by field, and
  bring back an old version from its history.
- **Protocols**: gRPC from `.proto` files, Socket.IO, MQTT 3.1.1 (subscribe
  with QoS, publish, retain), GraphQL subscriptions over WebSocket, and the
  HTTP version per request.
- **Auth and network**: Digest, AWS Signature V4 and JWT auth, client
  certificates, a proxy (WebSockets included), turning the certificate
  check off per request, a cookie jar you can edit, and simulated Fast 3G,
  Slow 3G or offline.
- **Secrets**: encrypted with the key in the OS keyring, or read from
  1Password, Bitwarden or Vault.
- **Tests**: JSON Schema and OpenAPI response checks, comparing a response
  with a saved example, crypto helpers and Faker-style dynamic variables
  in scripts, and Visualize to draw a response as a table or chart.
- **Runs**: data files (CSV or JSON), iterations, retries, a schedule, a
  simple load test, JSON, JUnit and HTML reports, what newly fails since
  the last run, and the last 20 runs kept.
- **Command line**: `reqlo run` and `reqlo send`, which take a folder or
  file from a repository, with a Docker image and a GitHub Action.
- **Mocks**: several example responses per request, served on localhost,
  recorded from the real API or from calls through a local proxy.
- **Responses**: a 100 MB body opens whole and stays smooth, JSON filter
  and table views, XML indenting with XPath, timing details and a trend
  chart.
- **Collections**: find and replace with undo, sync with an OpenAPI spec,
  Markdown docs and an HTML docs page.
- **Workspace**: search everything, compare environments, `.env` and
  Postman environment files, password-protected export, a daily backup
  (7 kept), more than one window, picking several requests at once.
- **App**: English and Vietnamese, larger or smaller text, an accent
  colour, keyboard navigation in the sidebar and history, and a check for
  new versions that can download and install them.

## [2.0.0]

Reqlo is now a native desktop app written in Rust, on GPUI. It replaces the
TypeScript web app, which ends at the `web-final` tag.

### Changed

- One app per platform instead of a web page: Linux (`.deb`, `.rpm`,
  `.tar.gz`), Windows (`.zip`) and macOS (`Reqlo.app`), each for x64 and
  ARM.
- Data lives in one SQLite file in your data directory (`reqlo/reqlo.db`)
  instead of the browser's IndexedDB. No server, account or external
  database.
- Requests are sent from the app itself, with no CORS and no proxy: every
  header goes out as written, `Cookie`, `Host` and `Origin` included.
- Scripts run in an embedded QuickJS sandbox.

### Added

- Everything the web app did, rebuilt natively:
  - collections, nested folders and inherited defaults
  - environments and globals
  - history and compare
  - the collection runner
  - assertions and extract rules
  - pre-request and post-response scripts
  - Basic, Bearer, API key and OAuth 2.0 auth
  - GraphQL with schema completion
  - WebSocket
  - SSE streaming
  - mocks
  - code snippets in 9 languages
  - the command palette and keyboard shortcuts
- Import from cURL, Postman, Insomnia, OpenAPI, HAR and Reqlo exports.
  Export to Reqlo, Postman, OpenAPI, a Git folder or HAR. A web app export
  reads straight in.
- `{{variable}}` completion in the URL, key/value rows, form fields and
  auth.
- Params and headers can be edited as `Key: Value` text.
- A JSON body bar that checks and formats.
- Previews for image, HTML and PDF responses, and saving a response to a
  file.
- Light and dark themes, and Phosphor icons.

### Fixed

- A response over 1 MB no longer freezes the window: Body shows its first
  megabyte as plain text, and the whole body can be saved to a file.

## [1.6.0]

### Added

- Drag-and-drop tab reordering, and a tab right-click menu (Close, Close
  others, Close to the right, Duplicate tab).
- Find-in-response (⌘F): search and highlight matches in a response body,
  with next/previous navigation. Available on any plain-text body view,
  including a streaming response's Raw tab.
- The "Getting started" checklist's items are now actionable — clicking
  one opens the command palette, creates a request, or toggles dark mode
  directly instead of only describing what to do — and shows a one-time
  toast when the last item is checked off.
- A skeleton screen while the workspace hydrates from IndexedDB, tracing
  the eventual sidebar/tab-bar/request-builder layout, replacing a bare
  "Hydrating local workspace…" line.

### Fixed

- Duplicating a tab from its new context menu no longer performs a
  redundant extra store update (it already opens the duplicate's tab
  once, not twice).

### Changed

- Sidebar, Workspace and TabBar now read the store through selectors
  instead of subscribing to the whole state, and sidebar rows are
  memoized — editing one request (or any other unrelated store update,
  like a WebSocket frame arriving) no longer re-renders the entire
  collection tree on every keystroke.
- The Monaco `options` object in the body/snippet code editors is now
  memoized — a fresh object on every render was calling the editor's
  `updateOptions()` on every keystroke even when nothing had changed.

## [1.5.2]

### Fixed

- Collection/folder `defaults` no longer leak secret-marked variables into
  exported workspaces, and are no longer silently dropped by the git-tree
  export or omitted (with no warning) by the Postman exporter.
- Deleting a folder or collection now closes any open WebSocket sessions
  among the deleted requests, fixes up `activeTabId` when the active tab's
  request was removed, and correctly clears the sidebar selection — all
  three delete actions (request/folder/collection) now share one cleanup
  path instead of drifting independently.
- The Python code-snippet generator no longer emits invalid syntax for a
  JSON body (`true`/`false`/`null` aren't valid Python literals) and now
  actually includes `import requests`. The fetch and Node generators no
  longer send a JSON body as the literal text `"[object Object]"`.

### Changed

- Removed 38 unused `src/components/ui/` scaffold files and the 27
  dependencies used only by them, plus one independently-unused dependency
  (`zod`).
- Updated all dependencies within their existing `package.json` semver
  ranges.

### Added

- Unit test coverage for `compare.ts`, `fuzzy.ts`, and
  `download-response.ts`, previously untested; raised the coverage floor in
  `vitest.config.ts` to match.
- A `version` field on `package.json`.
- This changelog.
