# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

This changelog starts at v1.5.2. For earlier releases, see the git history.
Releases before 2.0.0 are the TypeScript web app.

## [2.2.0]

Git is home: a collection synced to a folder in a repository is committed,
pulled and pushed from Reqlo, with each request's changes and past in view.

### Added

- **Git section on a synced collection's page**: the folder's branch, how
  far it is from its remote and the files changed since the last commit.
  Commit just that folder with a message, push (the first push sets its
  upstream), and pull, fast-forward only, after which the collection
  takes what was pulled. Git runs without a terminal prompt, and its own
  errors are shown as it says them.
- **See a request's changes before committing**: click a changed file
  for its changes field by field (`url`, `headers[0].value`, the body by
  line) instead of raw JSON lines; a request renamed since is matched to
  its old file.
- **A request's Git history**: right-click a request for the commits that
  changed it, followed through renames, what bringing each back would
  change, and a button that does it, keeping the request's place and the
  secrets the files leave out.

## [2.1.0]

Leaving Postman loses nothing: its scripts run as written, its whole data
export imports in one go, and responses are checked against their schema.

### Added

- **Postman scripts run as written**: `pm.test`, `pm.expect` with the chai
  chains, `pm.response`, `pm.request.headers`, every variable scope, and
  the older `postman.*`, `tests[...]` and `responseBody`. Imported Postman
  collections keep their scripts on; collection and folder scripts run
  ahead of each request's own, and a script calling something Reqlo can't
  run yet (`pm.sendRequest`, ...) comes in off, with the import naming it.
- **Import a whole Postman data export**: the zip from *Export data*, or
  the folder it unpacks to: every collection, environment and the globals,
  with one summary.
- **JSON Schema tests**: check the body, or the part at a path, against a
  schema and see each field that's off. OpenAPI imports add one per
  operation from its success response, and spec sync keeps it current.
- Collections: find and replace (with undo), sync to a folder, sync with
  an OpenAPI spec, import a Git folder export back, Bruno and Hoppscotch
  import, Markdown docs and an HTML docs page.
- Runs: data files (CSV or JSON), iterations, retries, a schedule, JSON,
  JUnit and HTML reports, what newly fails since the last run, the last
  20 runs kept, and `reqlo run` / `reqlo send` on the command line.
- Requests: gRPC, Socket.IO, HTTP version per request, Digest, AWS SigV4,
  JWT auth, client certificates, a proxy, a cookie jar, a load test,
  timing details, a response trend chart, JSON filter and table views,
  several example responses with mocks served on localhost.
- Workspace: search everything, compare environments, `.env` and Postman
  environment files, secrets encrypted with the key in the OS keyring,
  password-protected export, more than one window, a new-version notice.
- Languages: English and Vietnamese.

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
