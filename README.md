# reqlo [![Rust][rust-img]][rust] [![Release][release-img]][release]

``reqlo`` is a local-first API client for the desktop, written in Rust on [GPUI](https://www.gpui.rs).

![A request and its response in Reqlo](docs/screenshots/request.png)

Everything you compose (requests, collections, environments, history) lives in one SQLite file on your machine, so there's no account, no sync server, and no request ever leaves your machine except the one you actually send.

``reqlo`` may look like [Postman](https://www.postman.com/) or [Insomnia](https://insomnia.rest/) at a glance, but it's built from scratch for a single workflow: open it, paste a cURL command or build a request by hand, send it, and keep working, with no cloud workspace required.

**Non-goal:** an account or login is never required to use ``reqlo``'s core features. Any future sync or team feature has to stay optional on top of them, never a gate in front of them.

Features
--------

* **Collections & nested folders**: organize requests in folders nested to any depth; drag to reorder or re-parent.
* **Collection & folder defaults**: set auth, headers, query params and variables once on a collection or folder and let everything under it inherit them. A request set to **Inherit** takes the nearest ancestor that defines one.
* **Environments & globals**: swap `{{VARIABLE}}` values per environment without touching the request, with suggestions as you type and a preview of what a request resolves to.
* **Import from cURL, Postman, Insomnia, OpenAPI, HAR or a Reqlo export**: anything that can't translate 1:1 is reported as a warning instead of dropped in silence.
* **Export back out**: a collection exports as a Reqlo file, a Postman v2.1 collection, an OpenAPI 3.1 document, or a Git-friendly folder of plain files; history exports as HAR. Whatever the target format can't hold is listed.
* **Request chaining**: extract a value from one response by JSON path and feed it into later requests.
* **Collection Runner**: run every request in a collection or folder in order and see pass/fail, timing and checks for each step.
* **Scripting, before and after**: a pre-request and a post-response script run in a sandboxed QuickJS engine. A post-response script gets the `response`, can write environment variables, and can declare checks with `test(name, fn)` and `expect()`.
* **Assertions**: declarative pass/fail checks on status or JSON body, counted together with script tests.
* **Auth**: Basic, Bearer, API key (header or query), and OAuth 2.0 (authorization code with PKCE, or client credentials), with expired tokens renewed before a send.
* **GraphQL**: introspect a schema and get completion while writing a query.
* **Local mock responses**: switch a request to mock mode and get a saved response back instantly, with zero network calls; any response can be saved as the mock.
* **Streaming responses**: `text/event-stream` renders live, event by event.
* **WebSocket client**: a two-way message console with direction and size per frame, a filter, and saved drafts. Headers and auth go on the handshake.
* **History**: every send is recorded and searchable, with side-by-side comparison.
* **Code snippets**: copy a request as cURL, fetch, Axios, Python, Go, Rust, Java, C# or PHP.
* **Command palette** (Ctrl+K) and keyboard shortcuts for the common actions.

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
| `crates/http` | sending HTTP and WebSocket requests |
| `crates/store` | the SQLite store |

Testing
-------

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace

CI runs the same three on every push to `main`. `script/drive-headless` runs the app on a virtual X display and drives it from a script (clicks, typing, screenshots), so the UI can be checked without opening a window on your desktop.

[rust-img]: https://github.com/warriors-vn/reqlo/actions/workflows/rust.yml/badge.svg?branch=main
[rust]: https://github.com/warriors-vn/reqlo/actions/workflows/rust.yml
[release-img]: https://img.shields.io/github/v/release/warriors-vn/reqlo
[release]: https://github.com/warriors-vn/reqlo/releases
