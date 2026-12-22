<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/logo-dark.svg">
    <img src="assets/logo/logo.svg" alt="Rustman" width="128" height="128">
  </picture>
</p>

# Rustman

**English** | [Tiếng Việt](README.md)

[![CI](https://github.com/nhamtrieu/rustman/actions/workflows/ci.yml/badge.svg)](https://github.com/nhamtrieu/rustman/actions/workflows/ci.yml)

A Postman-style API client written in Rust (egui + reqwest). Native, a single binary, no account or cloud required.

## Download

The [Releases](https://github.com/nhamtrieu/rustman/releases) page has two kinds of builds:

- **Stable** (`v0.2.0`, ...): published when a version tag is pushed.
- **Nightly**: rebuilt after every push to `main`. File names never change, so links always point to the latest build, e.g. [rustman-nightly-amd64.deb](https://github.com/nhamtrieu/rustman/releases/download/nightly/rustman-nightly-amd64.deb). It may be unstable.

| OS | Installer | Archive |
|---|---|---|
| Ubuntu / Debian (x86_64) | `rustman-…-amd64.deb`: `sudo apt install ./rustman-…-amd64.deb`, with the icon and an app-menu entry | `…-x86_64-unknown-linux-gnu.tar.gz`; dock icon: `scripts/install-desktop.sh ./rustman` |
| macOS Apple Silicon / Intel | `rustman-…-macos-arm64.dmg` / `…-macos-x64.dmg`: drag Rustman to Applications | `…-aarch64-apple-darwin.tar.gz` / `…-x86_64-apple-darwin.tar.gz` |
| Windows (x86_64) | `rustman-…-x64.msi`: installs into Program Files with a Start Menu shortcut | `…-x86_64-pc-windows-msvc.zip` |

Each build comes with `SHA256SUMS.txt`. The macOS build is not signed by Apple: the first time, right-click Rustman → Open (or `xattr -d com.apple.quarantine /Applications/Rustman.app`). Windows SmartScreen may warn because the installer is not signed: choose *More info* → *Run anyway*.

## Running from source

```bash
cargo run --release
```

On Linux you need the system libraries for winit/wgpu (X11/Wayland, xkbcommon). The file picker uses xdg-desktop-portal.

To get the right icon in the Linux dock/taskbar (GNOME, KDE, ...) and list Rustman in the app menu, install the launcher for the current user after building:

```bash
scripts/install-desktop.sh            # uses target/release/rustman
scripts/install-desktop.sh --uninstall
```

## Features

- **Requests**: GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS/QUERY (the new IETF method: a safe, idempotent query with a body), query params synced both ways with the URL, headers, multiple tabs (right-click a tab: New Request, Duplicate Tab, Close / Force Close Tab, Close Other Tabs, Close All Tabs, Force Close All Tabs).
- **Body**: raw (JSON with highlighting, validation and Beautify; Text/XML/HTML/JS), x-www-form-urlencoded, form-data (text + file), binary, GraphQL.
- **Auth**: Bearer, Basic, API Key (header/query), Digest (answers the 401 challenge; MD5, SHA-256, `-sess`), OAuth 2.0, AWS Signature v4 (including a session token for temporary credentials), and "Inherit auth from parent" to use the auth of the nearest folder or of the collection.
- **OAuth 2.0** (per request or collection): Authorization Code, Authorization Code (PKCE, SHA-256/plain), Implicit, Password Credentials and Client Credentials grants. *Get New Access Token* opens the browser; if the Callback URL is `http://localhost:<port>` or `127.0.0.1`, Rustman catches the redirect itself, otherwise paste the URL the browser lands on into the dialog. Client credentials can be sent as a Basic header or in the body; supports Scope, State, Audience, Resource and Refresh Token URL. The token goes into a header (custom prefix) or the `access_token` query param; shows expiry, *Refresh*/*Clear* buttons, and *Auto-refresh*: expired tokens are refreshed before sending (in the Collection Runner too). Token requests show up in the Console. `{{variables}}` work in every field.
- **Per-request settings**: timeout, follow redirects, verify SSL.
- **Proxy** (Settings → Proxy): use the system proxy (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`) or a custom one (host:port, apply to HTTP and/or HTTPS, Basic auth, bypass list: domains, `*.domain`, IPs, CIDRs; localhost is bypassed by default). Applies to every request: tabs, runner, `pm.sendRequest`, OAuth 2.0, MCP.
- **Certificates** (Settings → Certificates): add CA certificates (PEM files, trusted in addition to the built-in roots) and per-host client certificates for mutual TLS (`api.example.com`, `*.example.com`, optionally with `:port`), CRT + KEY in PEM format.
- **Scripts** (the *Scripts* tab of requests, folders and collections): JavaScript run *Pre-request* (before sending) and *Post-response* (after the response arrives), with a Postman-compatible `pm` API. Order: the collection's scripts, then those of each folder containing the request (outermost first), then the request's own. See [Scripts](#scripts).
- **Test Results**: `pm.test` results (PASS/FAIL/SKIPPED, filterable by status) and script errors with line numbers.
- **Response**: status/time/size, pretty highlighted JSON (line-virtualized, so large responses stay smooth), Raw, Headers, Cookies, Info, Copy, Save to file, *Save as Example*.
- **Examples** (the request's *Examples* tab): keep a response as an example (*Save as Example*) or add one by hand; each has a method/URL, status, headers and an editable body. Imported and exported with Postman collections (the item's `response`). Right-click a collection → *Mock from examples* creates a mock server that answers with them (`{{id}}` in the URL becomes `:id`).
- **Collections**: nested folders, drag and drop to reorder/move, rename/duplicate/delete, collection-level variables, auth and scripts. Folders have their own description, auth and scripts (right-click a folder → *Edit* / *Authorization* / *Scripts*); a folder set to *Inherit* passes its parent's auth through.
- **Environments & variables**: `{{var}}` everywhere, precedence environment > collection > globals; dynamic variables `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`, `{{$randomEmail}}`...; defined/undefined variables are highlighted green/red, hover to see the resolved value.
- **Console** (status bar → Console, or Ctrl+Alt+C): logs every request sent, with the resolved URL, request/response headers and bodies, timing, size and errors; filter by text or errors only; right-click to copy the URL/response.
- **Toolsets (MCP)**: expose saved requests as *tools* for AI agents (Claude Code, Cursor, VS Code…). Rustman runs a local MCP server at `http://localhost:<port>/mcp` (Streamable HTTP). The request `{{variables}}` the agent should fill in become tool parameters (with description, required or optional); the rest are resolved from the active environment / collection. The *Connect* button provides a ready-made `claude mcp add --transport http …` command and JSON config. Agent tool calls are logged.
- **Terminal** (status bar → Terminal, or Ctrl+\`): a real shell in a PTY (bash/zsh/PowerShell) sharing the panel with the Console. Supports 16/256/truecolor, arrow keys, Ctrl+C/D/Z…, bracketed paste, mouse-wheel scrollback, full-screen programs (vim, htop). Ctrl+Shift+C or the copy button copies the screen.
- **WebSocket** (New → WebSocket, or type a `ws://` / `wss://` URL): *Connect* runs the handshake with the request's headers, auth, query params and `{{variables}}`; the *Message* tab is the composer (Text or JSON, `{{variables}}` filled in when sent, Ctrl+Enter sends). The lower pane lists sent and received messages with size and time (click one to expand it, pretty JSON, Copy), with search and Clear; *Handshake* shows the server's 101 headers. TLS uses the CA and client certificates from Settings and the request's *Verify SSL*. Connections and errors are logged in the Console and History. Not yet: proxies for WebSocket, binary messages to send, scripts.
- **Git for collections** (sidebar → Source Control, or right-click a collection → *Source control (Git)*): save a collection as a JSON file (`<name>.rustman.json`) in a Git repository, open one from a repository, or clone a repository and open the collections in it. Rustman writes the file on every change and reloads the collection when the file changes (pull, branch switch, another editor): open tabs without edits show the new version, tabs with edits keep them. The panel shows the branch (switch / create), ↑ahead ↓behind, Pull / Push / Fetch, the change with its diff, Discard, a commit box (only the collection file is committed; other files in the repository are left alone), the commits that touched the file, and *Restore this version*. A merge conflict in the file is reported and the merge can be aborted. Tokens, passwords, API keys and client secrets stay out of the file (values that are only `{{variables}}` are kept) and come back from the local workspace after a pull, unless *Write secrets into the file* is on. Fields left at their default are not written, so diffs only show real changes. Git is the system `git`, so your config, SSH keys and credential helpers apply.
- **Cookie jar** shared across requests (Tools → Clear cookies to reset).
- **History** of sent requests.
- **Import**: Postman Collection v2.1 (including folder scripts, auth, descriptions and examples), Postman Environment, OpenAPI 3 / Swagger 2 (JSON or YAML, creates both a spec and a collection), cURL commands (you can paste one straight into the URL bar). The *From Postman* tab imports straight from a Postman account through the Postman API: paste an API key (Postman → Settings → API keys, or set `POSTMAN_API_KEY`), pick a workspace and tick the collections/environments to bring over, no file export needed. The key stays in memory and is never written to disk.
- **Specs**: edit OpenAPI (YAML/JSON) with an endpoint list and live syntax errors alongside; *Generate Collection* builds a collection (folders by tag, a `{{baseUrl}}` variable, path params as variables, query/headers, sample bodies from schemas).
- **Mocks**: local mock server (`http://localhost:<port>`). Each route has a method (or ANY), a path like `/users/:id` or `/files/*`, status, headers, body and delay. Bodies/headers can use `{{id}}` (path params), query params and dynamic variables such as `{{$guid}}`. CORS is open, incoming requests are logged, and route changes take effect while the server is running.
- **Datasets**: editable data tables, import CSV/JSON, export CSV. Column names are variable names.
- **Collection Runner** (right-click a collection → *Run collection*): pick requests, iterations, delay and a dataset (iteration n uses row n; columns override other variables). Requests run in order with their scripts: variables set by one request are visible to the next, and `pm.execution.setNextRequest` changes the order. A request *Passed* when all its tests pass (with no tests, when status < 400); per-test results are shown under each request. All requests and `console.log` output also go to the Console.
- **Documents**: Markdown notes (headings, lists, checklists, code blocks, **bold**, *italic*, `code`) with Edit/Preview modes.
- **Export**: Postman Collection v2.1 (including folder scripts and auth), Postman Environment.
- **Code snippets** (right panel, syntax highlighted): 34 languages/libraries — C libcurl, C# HttpClient/RestSharp, cURL, Dart dio/http, Go, HTTP, Java OkHttp/Unirest, JavaScript Fetch/jQuery/XHR, Kotlin OkHttp, NodeJs Axios/Native/Request/Unirest, Objective-C, OCaml, PHP cURL/Guzzle/HTTP_Request2/pecl_http, PowerShell, Python http.client/Requests, R httr/RCurl, Ruby, Rust reqwest, HTTPie, wget, Swift. Options: indentation, follow redirects, long-form cURL options, line continuation character.
- Light/dark theme, workspace autosave.

## Command line (CI)

`rustman run` runs a collection without opening the app, like `newman run`:

```bash
rustman run collection.json -e dev.postman_environment.json -d users.csv \
  -r cli,junit --reporter-junit-export results.xml
```

- `<collection>`: a Postman Collection v2.1 file, or the name of a collection in the Rustman workspace. When taken from the workspace, the app's globals, proxy and certificates are used as well.
- `-e` environment file or workspace environment name; `-g` globals file; `-d` CSV/JSON file (or dataset name), one row per iteration; `-n` number of iterations.
- `--folder <name>` (repeatable) runs only that folder/request; `--env-var k=v`, `--global-var k=v`; `--delay-request`, `--timeout-request`, `-k/--insecure`, `--bail`.
- Certificates: `--ssl-extra-ca-certs`, `--ssl-client-cert`, `--ssl-client-key`. Proxy comes from `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY`.
- Reports: `-r cli,json,junit`, `--reporter-json-export`, `--reporter-junit-export`; `--export-environment`, `--export-globals` write variables back after scripts run.
- Exit codes: `0` when everything passes, `1` on any test/script/request failure (`-x` to always return 0), `2` on invalid usage. Run `rustman --help` for the full list.

## Scripts

Scripts are JavaScript (embedded QuickJS engine). Each script runs in its own sandbox, limited to 30 seconds and 128 MB.

| API | Description |
|---|---|
| `pm.environment`, `pm.collectionVariables`, `pm.globals` | `get`, `set`, `unset`, `has`, `clear`, `toObject`, `replaceIn`. Changes are saved to the workspace. |
| `pm.variables` | Reads with precedence local > data > environment > collection > globals; `set` only lasts for the current request run. `replaceIn("{{x}}")`. |
| `pm.iterationData` | The dataset row of the current iteration (read-only). |
| `pm.request` | `method`, `url` (`toString`, `getHost`, `getPath`, `query.add/upsert/remove`), `headers` (`get`, `add`, `upsert`, `remove`), `body.raw`. Editable in Pre-request. |
| `pm.response` | `code`, `status`, `responseTime`, `responseSize`, `headers.get`, `cookies.get`, `text()`, `json()`. |
| `pm.test(name, fn)`, `pm.test.skip` | Declare tests. |
| `pm.expect(x)` | Chai-style assertions: `equal`, `eql`, `deep`, `not`, `a/an`, `include`, `property`, `nested.property`, `lengthOf`, `above/below/least/most/within`, `keys`, `members`, `oneOf`, `match`, `ok/true/false/null/undefined/empty/exist`, `throw`, `jsonSchema`. |
| `pm.response.to...` | `have.status(200)`, `have.header(name[, value])`, `have.body(...)`, `have.jsonBody(path, value)`, `have.jsonSchema(schema)`, `be.ok/success/clientError/serverError/error/notFound/json`. |
| `pm.sendRequest(req[, callback])` | Send an extra request (a URL or `{url, method, header, body}`); use `await` or a `(err, res)` callback. These requests also appear in the Console. |
| `pm.execution.setNextRequest(name \| null)` | Runner: jump to the request with that name, `null` to end the iteration. |
| `pm.execution.skipRequest()` | Pre-request: don't send this request. |
| `pm.info` | `requestName`, `requestId`, `iteration`, `iterationCount`, `eventName`. |
| `console.log/info/warn/error` | Write to the Console. |
| `require(name)` | The same libraries as the Postman sandbox, loaded on first use: `crypto-js` 4.2, `lodash` 4.17, `moment` 2.30, `tv4`, `ajv` 6, `chai` 4 (unmodified originals, licenses in `src/script/lib/LICENSES.md`); `uuid`, `buffer`, `querystring`, `util`, `xml2js` (`parseString`, `Parser`, common options), `atob`, `btoa`. |
| Globals | `CryptoJS`, `_` (lodash), `tv4`, `xml2Json(xml)`, `Buffer`, `TextEncoder`/`TextDecoder`, `crypto.getRandomValues`, `atob`/`btoa`. |
| Legacy syntax | `tests["name"] = condition`, `postman.setEnvironmentVariable`, `responseBody`, `responseCode`... |

Proxy/certificates not yet supported: SOCKS proxies, PFX/PKCS#12 files and password-protected private keys (convert to PEM with `openssl pkcs12 -in c.pfx -out c.pem -nodes`).

Not yet supported: `cheerio`, `csv-parse`, `postman-collection`, other Node modules (`url`, `crypto`, ...), `pm.vault`. Toolsets (MCP) send requests without running scripts.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Ctrl+Enter | Send request |
| Ctrl+S | Save request |
| Ctrl+T | New tab |
| Ctrl+W | Close tab |
| Ctrl+Alt+W | Close tab, discarding unsaved changes |
| Ctrl+O | Import |
| Shift+click / Ctrl+click (sidebar) | Select multiple requests / folders |
| Delete (sidebar) | Delete selected items (macOS: Cmd+Backspace) |
| Ctrl+\\ | Toggle sidebar |
| Ctrl+Alt+C | Toggle Console |
| Ctrl+\` | Toggle Terminal |

## Data

The workspace is saved to `~/.local/share/rustman/workspace.json` (Linux). Set `RUSTMAN_DATA_DIR=/some/path` to use another directory (portable mode).

## Code layout

| File | Contents |
|---|---|
| `src/main.rs` | Entry point: dispatches to `rustman run` (CLI) or opens the app window |
| `src/model.rs` | Data model (Request, Collection, Environment, ...) |
| `src/vars.rs` | `{{var}}` substitution |
| `src/http.rs` | Building and sending requests (reqwest) |
| `src/oauth2.rs` | OAuth 2.0: grants, PKCE, localhost callback listener, token refresh |
| `src/run.rs` | Collection run loop (shared by the Runner tab and `rustman run`) |
| `src/cli.rs` | `rustman run` command: argument parsing, cli/json/junit reporters |
| `src/ws.rs` | WebSocket connection: handshake from a prepared request, rustls TLS, message relay |
| `src/gitsync.rs` | Collections in Git: the file format (compact, without secrets), file/collection sync decisions, running `git` (status, commit, pull, push, branches, diff, clone) |
| `src/exec.rs` | Running one request end to end: pre-request script → variable substitution → send → post-response script |
| `src/script.rs` | QuickJS script sandbox, passing variables/request/response as JSON, `pm.sendRequest` |
| `src/script/prelude.js` | The `pm` API (variables, request, response, `pm.test`, `pm.expect`, JSON schema, ...) written in JS |
| `src/script/require.js` | `require()` for scripts, Node-style modules (`uuid`, `buffer`, `querystring`, `util`, `xml2js`), `crypto.getRandomValues` |
| `src/script/lib/` | Bundled JS libraries (crypto-js, lodash, moment, tv4, ajv, chai) with `LICENSES.md` |
| `src/sign.rs` | AWS Signature v4 signing, Digest header computation; HMAC-SHA256 and MD5 |
| `src/import.rs` | Postman import/export, cURL parsing |
| `src/openapi.rs` | OpenAPI 3 / Swagger 2 parsing, collection generation |
| `src/mock.rs` | Mock HTTP server (tokio) |
| `src/dataset.rs` | CSV/JSON reading and writing for datasets |
| `src/mcp.rs` | MCP server for toolsets (JSON-RPC: initialize, tools/list, tools/call) |
| `src/postman_api.rs` | Postman API client: lists workspaces, downloads collections/environments to import |
| `src/codegen.rs` | Code snippet generation for 34 languages + syntax highlighter |
| `src/storage.rs` | Workspace load/save |
| `src/theme.rs` | Light/dark palettes (measured from Postman), fonts, egui style |
| `src/pm.rs` | Hand-drawn Postman-style widgets: tabs, checkbox, radio, toggle, key/value table, code viewer |
| `src/icons.rs` | Phosphor icon codepoints |
| `src/app.rs` | Overall state, logic and layout |
| `src/app/chrome.rs` | Menu bar, header + search, tab bar, status bar, right panel (Code / Info) |
| `src/app/sidebar.rs` | Sidebar: collection tree, environments, specs, mocks, datasets, documents, history |
| `src/app/request.rs` | Breadcrumb, URL bar, Params/Auth/Headers/Body/Settings |
| `src/app/response.rs` | Response pane |
| `src/app/dialogs.rs` | Dialogs |
| `src/app/oauth.rs` | OAuth 2.0 token flow and the waiting-for-login dialog |
| `src/app/examples.rs` | The request's Examples tab, examples from responses |
| `src/app/postman.rs` | Import → *From Postman* |
| `src/app/environment.rs` | Environment / globals tab |
| `src/app/console.rs` | Console (request log) |
| `src/app/mocks.rs` | Mock server tab |
| `src/app/runner.rs` | Collection runner |
| `src/app/toolsets.rs` | Toolset tab (tool selection, parameters, running the MCP server) |
| `src/app/terminal.rs` | Integrated terminal (portable-pty + vt100) |
| `src/app/views.rs` | Spec, dataset and document tabs; shared header; Markdown renderer |
| `src/app/websocket.rs` | WebSocket tabs: connect / disconnect, message composer, message log |
| `src/app/git.rs` | Source Control panel and keeping linked collections in step with their files |

## License

Rustman is released under the [MIT](LICENSE) license.

Fonts: Inter, IBM Plex Mono (SIL OFL 1.1); icons: Phosphor (MIT). License files are in `assets/fonts/`. Bundled JS libraries: see `src/script/lib/LICENSES.md`.

## Tests

```bash
cargo test
# End-to-end tests against a local echo server (optional):
RUSTMAN_TEST_URL=http://127.0.0.1:18765 cargo test
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to report bugs, suggest features and send pull requests. Everyone taking part is expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md). Please report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md); accessibility support is described in [ACCESSIBILITY.md](ACCESSIBILITY.md).
