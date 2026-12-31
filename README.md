<img src="crates/app/resources/icon.png" width="96" alt="">

# reqlo [![Rust][rust-img]][rust] [![Release][release-img]][release]

``reqlo`` is a local-first API client for the desktop, written in Rust on [GPUI](https://www.gpui.rs).

![A request and its response in Reqlo](docs/screenshots/request.png)

Everything you compose (requests, collections, environments, history) lives in one SQLite file on your machine, so there's no account, no sync server, and no request ever leaves your machine except the one you actually send.

``reqlo`` may look like [Postman](https://www.postman.com/) or [Insomnia](https://insomnia.rest/) at a glance, but it's built from scratch for a single workflow: open it, paste a cURL command or build a request by hand, send it, and keep working, with no cloud workspace required.

**Non-goal:** an account or login is never required to use ``reqlo``'s core features. Any future sync or team feature has to stay optional on top of them, never a gate in front of them.

Features
--------

* **Collections & nested folders**: organize requests in folders nested to any depth; drag to reorder or re-parent. Ctrl-click (⌘-click on macOS) or Shift-click picks several requests to move or delete at once.
* **Find and replace**: change text in every request of a collection or folder at once, say a hard-coded host into `{{BASE_URL}}`, in the URL, params, headers, body and auth, with a count of the matches before anything changes and an Undo after.
* **Collection & folder defaults**: set auth, headers, query params and variables once on a collection or folder and let everything under it inherit them. A request set to **Inherit** takes the nearest ancestor that defines one.
* **Docs**: write notes in Markdown on a request, folder or collection and read them rendered. Descriptions come in from Postman, Insomnia and OpenAPI, and go back out to Postman and OpenAPI.
* **Environments & globals**: swap `{{VARIABLE}}` values per environment without touching the request, with suggestions as you type, a preview of what a request resolves to, and dynamic values made fresh at each use: `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}` and about 50 kinds of made-up test data under Postman's names, such as `{{$randomEmail}}`, `{{$randomFullName}}`, `{{$randomCity}}`, `{{$randomIP}}` or `{{$randomLoremSentence}}`. Scripts get them too, through `fake("randomEmail")` and `replaceIn(text)`.
* **Languages**: English and Vietnamese, following the system or picked in Settings. More are one file away (see [Contributing](#contributing)).
* **Accent colour**: *Settings → Accent colour* paints buttons, links, tabs, focus rings and the caret in blue, violet, green or five other colours instead of plain black and white; it suits light and dark alike and is kept.
* **Text size**: Ctrl + / Ctrl − (⌘ on macOS) make the whole interface larger or smaller, Ctrl 0 puts it back; Settings has the same, and the size is kept.
* **Compare environments**: see which variables one environment (or the globals) lacks or holds another value for, secrets masked, and copy the missing ones over.
* **Environment files**: Import a `.env.staging` file or a Postman environment to get an environment of that name (a Postman globals file goes into the globals), or use Import on an environment to add a file's variables to it. Export an environment as a Postman environment or a `.env` file; secret values are left out. Variables that look like credentials are masked when imported.
* **Import from cURL, Postman, Insomnia, OpenAPI, WSDL, HAR or a Reqlo export**: anything that can't translate 1:1 is reported as a warning instead of dropped in silence. A WSDL becomes one SOAP request per operation, posted to the service's address with its SOAPAction and a sample envelope filled in from the schema (SOAP 1.1 or 1.2, document or rpc). Or drag the files (or a Bruno folder) onto the window. A collection made from an OpenAPI file remembers it: **Sync with spec** reads it again after the spec changed, adds new operations (into their tag's folder), parameters, headers and bodies, keeps your edits, and names the requests the spec dropped instead of deleting them.
* **Slow network on purpose**: *Settings → Network speed* sends every HTTP request as over Fast 3G, Slow 3G or no connection at all, to see how an API, its timeouts and your scripts cope. The sidebar says so while it's on.
* **Record through a proxy**: *Import → Record calls through a proxy* starts a proxy on localhost; point an app, a script or a test run at it (`curl -x`, `HTTP_PROXY`) and every `http://` call it makes is passed on and listed as it happens. Save turns them into a collection, a folder per host, each response kept as a mock example (`https://` goes through unrecorded). Importing a HAR file keeps its responses as examples the same way.
* **Export back out**: a collection exports as a Reqlo file, a Postman v2.1 collection, an OpenAPI 3.1 document, or a Git-friendly folder of plain files, one per request, that imports back: edit it in the repo, import the folder, and the collection takes the changes (secrets left out of the files stay as they were); it also exports as a single HTML docs page, offline and searchable, with every request, its docs, example responses and a curl call; history exports as HAR. Whatever the target format can't hold is listed.
* **Sync to a folder**: point a collection at a folder, such as one in your Git repo, and every change is written there as that Git-friendly folder, secrets left out, so it gets committed with the code; requests you delete leave the folder too.
* **Git without leaving**: a synced collection's page shows the folder's branch, what changed since the last commit and how far it is from its remote; click a file to see what changed in it field by field (the URL, a header, the body's lines) rather than as raw JSON lines, renamed requests matched to their old file; commit just that folder with a message, push, and pull (fast-forward only), and the collection takes what was pulled. Git's own errors are shown as it says them. Right-click a request for its Git history: every commit that changed it, through renames, what bringing each back would change, and a button that does it, keeping where the request sits and the secrets the files leave out.
* **New version notice**: once a day Reqlo asks GitHub for the latest release and tells you once when a newer one is out, with a link to what's new. *Settings → Check now* asks at once and says whether you have the latest; the automatic check can be turned off there. *Update now* downloads the build for your computer, checks it against the release's SHA256SUMS and signature, puts it in place of the one you run and restarts into it; a `.deb` or `.rpm` install is left to the package manager, with a link to the release instead.
* **More than one window**: Ctrl+Alt+N (⌘⌥N) opens another window on the same data, with its own tabs; what one window saves shows up in the others within a couple of seconds.
* **Password-protected workspace export**: a workspace export leaves secrets out, unless you give it a password: then it keeps them and encrypts the whole file (AES-256-GCM, with a key drawn from the password by PBKDF2-SHA256). Importing it asks for the password.
* **`reqlo run` in CI**: run a collection folder or file straight from the repo, with a Docker image and a GitHub Action for it ([below](#in-ci)).
* **Secrets from your password manager**: give a variable the value `op://vault/item/field` (1Password), `bw://item/field` (Bitwarden) or `vault://path#field` (HashiCorp Vault) and Reqlo reads it with `op`, `bw` or `vault` when a send or run needs it, in the app and in `reqlo run`. What it reads stays in memory for five minutes and is masked in History.
* **Daily backups**: once a day Reqlo copies its whole database into a `backups` folder beside it and keeps the last 7; Settings lists them, and any one brings this workspace back as it was that day, with Undo. Settings turns it off.
* **Big responses stay smooth**: a body of several megabytes, up to 128 MB, is shown whole: JSON pretty-printed in the background and drawn a screenful of lines at a time, with its own search that jumps between matches; double-click a line to copy it.
* **Filter JSON responses**: type a path such as `$.data.items[*].id` or `$..name` under a JSON body to see only that part; the filter stays for the next send.
* **XML and SOAP responses**: shown indented, with the body as received under Raw. Filter them with XPath (`//User[@id='2']/Name`, `//item[last()]/@id`, `count(//item)`); a prefixed name such as `soap:Body` matches whatever namespace it is in. The same paths work in Extract and in Tests' body checks when the response is XML.
* **Visualize**: a post-response script can draw the response in a Visualize tab: `visualize.table(rows)`, `visualize.bar(rows, { x: "name", y: "count" })`, `visualize.line(…)` or `visualize.pie(…)`, drawn in Reqlo itself. Postman's `pm.visualizer.set(template, data)` works too: the Handlebars template (`{{#each}}`, `{{#if}}`, `{{@index}}`…) is filled and the page opens in your browser, with `pm.getData` for its scripts. Scripts → Visualize adds a ready-made example.
* **JSON as a table**: a JSON array of objects, or the part a filter picks, opens in a Table tab; click a column to sort it, and copy the rows as CSV.
* **Timing details**: click the duration to see where it went: DNS lookup, TCP connect, TLS handshake, waiting for the first byte, and the download, or that the send reused an open connection.
* **Response trend**: the chart icon beside the duration shows the request's last 30 sends from history: how long each took, the failed ones in red, with the median, the p95 and how many failed.
* **Request chaining**: extract a value from one response by JSON path and feed it into later requests. **Send first** names a request, such as a login, to send before this one on every send, with its scripts and extract rules, so the token is always fresh (chains work; loops are refused).
* **Collection Runner**: run every request in a collection or folder in order and see pass/fail, timing and checks for each step. Give it a CSV or JSON data file to run once per row, the row's columns filling in `{{variables}}`. Or just set Iterations to run it several times over; `{{$iteration}}` says which pass it is. Retries sends a request again, waiting a little longer each time, when it gets no response, a 5xx or a 429 (a failed check isn't retried). **Schedule** runs a collection or folder by itself every few minutes or hours while Reqlo is open, and pops up a notice when a request starts failing. The last 20 runs are kept under **Past runs**, each marking the requests that newly fail or got fixed since the run before, and any of them saves as a JSON report, JUnit XML for CI, or an HTML report to read or share (totals, each request with its status, time and checks, and a filter for the failures). `reqlo run` does the same from a terminal (see below).
* **Scripting, before and after**: a pre-request and a post-response script run in a sandboxed QuickJS engine. A post-response script gets the `response`, can write environment variables, and can declare checks with `test(name, fn)` and `expect()`. Both get `crypto` helpers: SHA-1/256/512 and MD5 hashes, HMACs, Base64 (`btoa`/`atob` too), `uuid()` and random hex.
* **Postman scripts run as written**: `pm.test`, `pm.expect` with the chai chains (`to.have.property`, `to.eql`, `to.include`, …), `pm.response.to.have.status(…)`, `pm.response.json()`, `pm.environment`/`pm.collectionVariables`/`pm.globals`/`pm.variables`, `pm.request.headers.add`, and the older `postman.setEnvironmentVariable`, `tests["…"]` and `responseBody`. Every variable scope reads and writes the request's variables; `pm.sendRequest` isn't supported yet. Imported Postman collections keep their scripts switched on, with collection and folder scripts copied ahead of each request's own; a script that calls something Reqlo can't run yet comes in switched off, and the import says which call.
* **Leave Postman in one step**: import the zip from Postman's *Settings → Data → Export data* (or the folder it unpacks to) and every collection, environment and the globals come in at once, with one summary of what arrived.
* **Assertions**: declarative pass/fail checks on status or JSON body, counted together with script tests.
* **Response schemas checked**: a JSON Schema test fails when the body, or the part at a path, doesn't match, and names each field that's off (`$.email: is required but missing`). Importing an OpenAPI spec gives every operation one from its success response, `$ref`s included, and syncing with the spec keeps it current. It runs in `reqlo run` too.
* **Auth**: Basic, Digest (MD5 or SHA-256, answered after the server's challenge), Bearer, API key (header or query), AWS Signature V4 (with a session token for temporary credentials), JWT (HS, RS or ES signed on every send, with `{{variables}}` in the claims and `iat`/`exp` added for you), and OAuth 2.0 (authorization code with PKCE, or client credentials), with expired tokens renewed before a send.
* **GraphQL**: introspect a schema and get completion while writing a query. Send a `subscription` and it runs over a WebSocket (graphql-transport-ws, or the older graphql-ws), each result showing up in Events as it arrives; Cancel stops it and keeps what came.
* **Local mock responses**: switch a request to mock mode and get a saved response back instantly, with zero network calls. Save several examples (a 200, a 404, an empty list) and pick which one the mock answers with; Postman examples import and export with them.
* **Compare with an example**: put the last response next to a saved example to see the status, content type and JSON fields that changed, field by field.
* **Cookie jar**: cookies servers set, redirects included, are kept per workspace and sent back to the same site; look through, add, edit and delete them in the Cookies dialog. A Cookie header you write yourself wins.
* **Proxy**: send through the system's proxy, none, or one you set in Settings (HTTP, HTTPS or SOCKS5, with a login and a list of hosts sent straight). WebSockets go through it too.
* **Client certificates**: give a PEM certificate and key to the hosts that ask for one (mutual TLS), set per host in Settings.
* **Self-signed certificates**: turn the certificate check off for one request, for a local server with a self-signed certificate; `curl -k` imports that way.
* **Streaming responses**: `text/event-stream` renders live, event by event.
* **WebSocket client**: a two-way message console with direction and size per frame, a filter, and saved drafts. Headers and auth go on the handshake.
* **Socket.IO client**: join a namespace with an auth payload, emit events as `event {json}` lines, and show only the events you pick. Pings are answered for you.
* **MQTT client**: connect to a broker over `mqtt://` or `mqtts://` (with Basic auth as the username and password), subscribe to topics with wildcards, and publish `topic message` lines at QoS 0, 1 or 2, retained if you like. What arrives shows in the same message log as a WebSocket.
* **HTTP version**: each request can speak HTTP/1.1 only, HTTP/2 only (prior knowledge over plain http) or pick automatically. The response shows which one it came over, and curl import and export carry the choice.
* **Load test**: right-click a request and choose Load test to send it many times, some at once. While it runs you see requests per second, p50/p95/p99, failures by status and a latency histogram.
* **gRPC requests**: pick .proto files, choose a service method, write the message as JSON (a sample is filled in) and get the reply decoded back to JSON, with the status, metadata and trailers. Plain or TLS, unary calls for now.
* **History**: every send is recorded and searchable, with side-by-side comparison.
* **Code snippets**: copy a request as cURL, fetch, Axios, Python, Go, Rust, Java, Kotlin, Swift, Dart, C#, PHP, Ruby or PowerShell.
* **Command palette** (Ctrl+K) and keyboard shortcuts for the common actions.
* **Search the whole workspace** (Ctrl+Alt+F): find text in every request's URL, params, headers, body, auth, scripts, checks and docs, and in the variables and docs of collections, folders and environments. Each result says where it was found and shows the line; click it, or press Enter for the first, to open it. Secret values are never searched.

Screenshots
-----------

| Collection Runner | History |
| --- | --- |
| ![Every request in a collection run in order, with checks](docs/screenshots/runner.png) | ![Every send recorded, searchable and comparable](docs/screenshots/history.png) |

Dark theme:

![Reqlo in the dark theme](docs/screenshots/dark.png)

Why this name?
---------------

``req`` for **request**, ``lo`` for **local**: the whole point of the app is that requests stay local. I wanted a name as short as the workflow it describes.

Installation
------------

Download a build for Linux (`.deb`, `.rpm` or `.tar.gz`), Windows (`.zip`) or macOS (`.zip` with `Reqlo.app`) from the [releases page][release]. The macOS build is ad-hoc signed, not notarized.

Data is stored in `reqlo/reqlo.db` under your data directory (`~/.local/share` on Linux).

### Running from the command line

`reqlo run` runs a collection the way the Runner does, without opening a window, so it fits a CI job or a terminal:

```sh
reqlo run "Shop API" --env Staging --data orders.csv --junit results.xml
```

It prints each request's result and exits 0 when all pass, 1 when any fails, and 2 when it can't run. `--folder` runs one folder, `--iterations` repeats the run, `--bail` stops at the first failure, `--retries 2` sends a request again when it gets no response, a 5xx or a 429, `--json` writes a JSON report, and `--html` writes a one-page HTML report to attach to the job. `--var name=value` sets a variable over the environment's. Run `reqlo run --help` for every option.

#### In CI

Instead of a collection's name, give `reqlo run` a file or folder in the repo: a collection synced to a folder for Git, a Bruno folder, or a Reqlo, Postman, Insomnia or OpenAPI file. `--env-file` takes a Postman environment or globals file, or a `.env` file. Nothing of the app's data is read or kept, so it runs on a fresh machine:

```sh
reqlo run api/ --env-file .env.staging --var token=$API_TOKEN --junit results.xml
```

The Docker image `ghcr.io/warriors-vn/reqlo` has just the command line, and the GitHub Action wraps it:

```yaml
- uses: warriors-vn/reqlo@main
  with:
    collection: api/
    env-file: .env.staging
    vars: token=${{ secrets.API_TOKEN }}
    junit: results.xml
```

`docker run --rm -v "$PWD:/work" ghcr.io/warriors-vn/reqlo run api/` does the same anywhere else (GitLab, Jenkins, a laptop).

`reqlo send` sends one saved request and writes the response body to stdout, so it pipes into other tools:

```sh
reqlo send "Get user" --env Staging --var id=42 | jq .name
```

`-i` adds the status line and headers, and `-o` writes the body to a file. It exits 1 when the request fails its checks or the server can't be reached. Sends and runs from the command line show up in the app's History and Past runs.

`reqlo mock` serves a collection's mocks on localhost, for a frontend or another service to call while the real API isn't there (the collection's menu in the app does the same, with a log of what it answered):

```sh
reqlo mock "Shop API" --port 4010
```

Each request with a mock answers its method and path; a `{{id}}` or `:id` segment matches anything and fills `{{id}}` in the body, and an `X-Reqlo-Example: <name>` header picks a saved example.

To build the mocks from the real API instead of by hand, record: whatever no mock answers goes to the real API, and each answer is kept in the collection as a new request with that response as its example. Call it once with the API up and from then on the mock answers it, with the API down too. In the app, fill in *Record from the real API* in the mock server's dialog; from the command line:

```sh
reqlo mock "Shop API" --record https://staging.shop.example
```

Building from source
--------------------

You need a stable Rust toolchain. On Debian/Ubuntu, install the system libraries first:

    sudo apt-get install -y clang mold pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
      libwayland-dev libfontconfig-dev libfreetype-dev libx11-dev libx11-xcb-dev \
      libxcb1-dev libvulkan-dev libasound2-dev libglib2.0-dev libssl-dev

Then:

    git clone https://github.com/warriors-vn/reqlo.git
    cd reqlo
    cargo run --release -p reqlo

The workspace has four crates:

| Crate | What it holds |
| --- | --- |
| `crates/app` | the GPUI desktop app |
| `crates/core` | the request model, importers and exporters, templating, scripting, runner |
| `crates/http` | sending HTTP, WebSocket, Socket.IO, MQTT and gRPC requests |
| `crates/store` | the SQLite store |

Testing
-------

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace

CI runs the same three on every push to `main`. `script/drive-headless` runs the app on a virtual X display and drives it from a script (clicks, typing, screenshots), so the UI can be checked without opening a window on your desktop.

Contributing
------------

Bug reports, ideas and pull requests are welcome.

* **Bugs and ideas**: open an [issue][issues]. For a bug, say what you did, what you expected and what happened, plus your OS and the Reqlo version (or commit). A screenshot, or a small collection export that shows the problem, helps a lot. Blank out tokens and passwords first.
* **Pull requests**:
  1. Fork the repo and branch off `main`.
  2. Build and run it as described in [Building from source](#building-from-source).
  3. Keep each pull request to one change. Add or update tests in the crate you touch; most logic lives in `crates/core`, which is tested without a UI.
  4. Before you push, run the three checks under [Testing](#testing). CI runs the same ones and fails on any warning.
  5. For a UI change, check it in the app, or with `script/drive-headless`. Add a screenshot to the pull request.
* **Commit messages** follow [Conventional Commits](https://www.conventionalcommits.org), for example `feat(runner): stop at the first failure` or `fix(auth): renew an expired token before sending`. Release notes are generated from them with [git-cliff](https://git-cliff.org), so `feat`, `fix`, `perf`, `refactor` and `docs` commits show up in the changelog.
* **Translations**: text the app shows lives in `crates/app/locales/<code>.yml`, one file per language, with `en.yml` as the source. Code asks for it with `t!("section.key")`. To add a language, copy `en.yml` to `<code>.yml`, translate the values (keep `%{name}` placeholders as they are), and add the code to `LANGUAGES` in `crates/app/src/i18n.rs`. A key a file doesn't have yet shows in English, and `cargo test` fails on a key the code uses that `en.yml` lacks.
* **Code style**: `cargo fmt` with the repo's `rustfmt.toml` (120 columns). Comments say why, not what.
* **Privacy**: Reqlo is local-first. A change must not send data anywhere the user didn't ask for, and must not need an account.

By contributing, you agree that your work is licensed under the project's [MIT license](LICENSE).

[issues]: https://github.com/warriors-vn/reqlo/issues
[rust-img]: https://github.com/warriors-vn/reqlo/actions/workflows/rust.yml/badge.svg?branch=main
[rust]: https://github.com/warriors-vn/reqlo/actions/workflows/rust.yml
[release-img]: https://img.shields.io/github/v/release/warriors-vn/reqlo
[release]: https://github.com/warriors-vn/reqlo/releases
