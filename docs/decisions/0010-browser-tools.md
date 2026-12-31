# ADR 0010 — Browser tools: one React app over a WASM module, in a worker that the page's policy binds

- **Status:** accepted
- **Date:** 2026-12-25
- **Changed by:** [ADR 0013](0013-jpeg-2000-of-our-own.md) (point 5: without the feature `jpeg2000`)
- **Issue:** #836 · **Requirement:** REQ-WEB-0001 to REQ-WEB-0007, REQ-TOOL-0013

## Context

0.7 brings `dcmkit` into the browser: static files on GitHub Pages, no server, and the promise that
patient data never leaves the machine. The roadmap fixes React, TypeScript, `wasm-bindgen` and a
Web Worker; the rest is open. These facts decide most of it:

- **A worker does not have the page's security policy.** GitHub Pages sends no headers of our
  choosing, so the Content Security Policy is a `<meta>` element, and a worker loaded from a URL
  takes its policy from its own response, which has none. Tried in Chromium, with a page that
  allows connections to its own origin only: a request to another origin was blocked in the page,
  **went out** from a worker loaded from its URL, and was blocked in a worker started from a
  `blob:` URL, which inherits the page's policy. The worker is what holds the file.
- **A panic cannot be caught.** On stable Rust, wasm32-unknown-unknown aborts on a panic; unwinding
  needs a nightly compiler and a rebuilt standard library. Running out of memory and a stack
  overflow end the module either way.
- **npm licenses.** What ships to users is React: 3 packages, all MIT. A lean build and test
  toolchain (Vite, its React plugin, TypeScript, Vitest, Biome, Playwright) is about 105 packages,
  60 of them builds for single platforms, and one is not under a permissive license: Lightning CSS
  (MPL-2.0), a fixed dependency of Vite 8. With ESLint, Prettier and axe-core, the tree has about
  200 packages, and also BlueOak-1.0.0, CC-BY-4.0 and more MPL-2.0. None of the packages needs its
  install script on Linux or Windows.
- **There is no `dcmkit` command for de-identification.** 0.3 delivered it in the library only, so
  a page for it has no native tool to be compared with.

## Decision

1. **Five tools:** dump, validation, JPEG to DICOM, image preview, and de-identification. The last
   two are added to the roadmap's three.
2. **One app with a page per tool**, at `/tools/` on the Pages site, beside the guide and `/api/`.
   The pages share the worker, the picked files and the links between them (from a finding to its
   element). The page is chosen in the URL's fragment (`/tools/#/dump`), because Pages cannot
   rewrite paths. No URL ever holds anything of a file.
3. **`dcmkit-wasm` is a package of the workspace, not published.** Its JavaScript API follows what
   our pages need and promises nothing. ADR 0009, point 7, allows publishing it later, which would
   break nobody (Backlog).
4. **Built with `wasm-bindgen` alone, by one `cargo xtask` command.** The crate is pinned to an
   exact version, and the command refuses a `wasm-bindgen` tool of another version. No `wasm-pack`,
   no nightly compiler.
5. *(Changed by [ADR 0013](0013-jpeg-2000-of-our-own.md), point 3: JPEG 2000 has no feature and is
   in every build; `jpeg-xl` is the only one.)*
   **One module with every codec**, the features `jpeg2000` and `jpeg-xl` included, as the preview
   shows what the library decodes. The build prints its compressed size. If those two features add
   more than 2 MB to the download, the preview gets a build of its own and the other pages one
   without them; only the worker's loader knows which.
6. **All work on a file happens in a worker, and the worker is started from a `blob:` URL** whose
   script only imports the real one, so that the page's policy binds it. A test in every supported
   browser holds this: a request from inside the worker to another origin must fail.
7. **The policy allows our own files and WebAssembly, nothing else:** no third-party scripts,
   fonts, analytics or error reports, and no storage that outlives the tab. The site shares its
   origin with the owner's other Pages projects, one more reason to store nothing.
8. **A crash costs the file, not the page.** Errors in a file are typed errors. After a panic, a
   stack overflow or running out of memory, the app discards the worker, says what happened and
   starts a new one. A de-identification run whose worker is lost is over, since its mapping went
   with it, and the page says so.
9. **Toolchain:** Vite, TypeScript, Vitest, Biome (format and lint in one, instead of ESLint and
   Prettier), Playwright, and axe-core for the accessibility checks; npm, on the Node.js LTS
   version pinned in `web/`. Styling is plain CSS. A new dependency that ships to users needs a
   reason in its PR.
10. **npm rules.** The lock file is committed, and installs follow it exactly, with install scripts
    off. A version is taken no earlier than a week after its release, security fixes excepted.
    **Licenses:** what ships to users is held to the list in `deny.toml`. So are build and test
    tools, except those named one by one with a reason in the gate: Lightning CSS and axe-core,
    both used unchanged and not shipped. `cargo xtask check` enforces it, and advisories too.
11. **Supported browsers:** the current versions of Chrome, Edge, Firefox and Safari, tested in the
    Chromium, Firefox and WebKit that Playwright ships. The build targets Vite's baseline (Chrome
    and Edge 111, Firefox 114, Safari 16.4); older versions down to it may work, untested.
12. **"The native results" are those of a `dcmkit` command of the same commit**, one per tool:
    `dump`, `validate`, `encapsulate`, `render`, and `deidentify`, a new command (REQ-TOOL-0013)
    that comes before its page. It is also the way for many files and for scripts, which a page
    is not. New UIDs and other replacements chosen at random differ from run to run; they are
    compared by whether they correspond one to one.
13. **De-identification says what it does not do**, before a file is saved: text burned into the
    image and recognizable faces stay (REQ-DEID-0002 leaves pixel data alone). Files of one run
    share one mapping, kept in memory only. A saved file is named after the SOP Instance UID it
    now has, or by a running number where it has none, never after the original file, whose name
    often holds a patient's name. The command follows the same rules.

## Consequences

- 0.7 waits for 0.6's rendering and all its codecs, not only for encapsulation. Dump, validation
  and de-identification need none of it and come first.
- The `blob:` worker is unusual, and a build tool's default would undo it silently. The test of
  point 6 is what keeps the promise.
- The policy stops requests to other origins, not to our own. That none of those carries anything
  of a file is held by a test, not by the browser.
- `<meta>` cannot stop other sites from framing the page. The tools have no sign-in and no stored
  data for such a page to abuse.
- The Definition of Done gains Node.js and a browser. Without them `cargo xtask check` skips the
  web steps and says so, as it does for other tools; CI runs them always.
- "Permissive licenses only" gets its first named exceptions, for tools that never reach a user.
- Whoever wants `dcmkit` in their own web page has to build the module until it is published.

## Alternatives rejected

- **A worker loaded from its URL**, the usual way: the page's policy would not reach the one place
  that handles the file.
- **A separate app per tool:** the module downloaded and started for each, no links between the
  tools, and the picked file lost on the way from one to the next.
- **MPL-free tooling** (esbuild with a build script of our own, Node's test runner, no axe-core):
  possible, but we would maintain the script and lose the accessibility checks, to avoid a license
  that asks nothing of someone who neither changes nor passes on the tool.
- **`wasm-pack`:** it wraps the same two steps and adds a tool to pin.
- **Unwinding panics:** needs nightly Rust, which the ground rules exclude, and does not help with
  memory or the stack.
- **pnpm:** stricter about undeclared dependencies, but one more tool to install and pin; npm comes
  with Node.js.
- **Comparing the de-identification page with the library called by the corpus harness**, without
  a command: enough for the test, but it would leave the feature without a tool for many files.
- **Publishing `dcmkit-wasm` in 0.7:** a JavaScript API designed, documented and versioned for
  users nobody has asked for yet.
