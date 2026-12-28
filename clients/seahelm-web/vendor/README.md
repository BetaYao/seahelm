# vendor/

`ghostty-web` 0.4.0-next.20.g1858a59 — vendored from npm, not a CDN: the gateway serves this
directory as a same-origin static site and cannot reach外部主机.

`ghostty-web.js` inlines its 416KB wasm as a `data:` URL, so the two files here
are the whole dependency. `__vite-browser-external-*.js` is a build stub for a
Node builtin the bundle never actually calls.

Refresh with:

    npm pack ghostty-web@<version>   # then copy dist/ghostty-web.js + the stub

`pdfjs/` — `pdfjs-dist` 4.10.38 (`legacy/build/pdf.min.mjs`,
`legacy/build/pdf.worker.min.mjs`, `cmaps/` and `standard_fonts/`), loaded on
demand when the timeline file preview opens a PDF so mobile and embedded WebKit
views render every page instead of only the first.

Refresh with:

    npm pack pdfjs-dist@<version>    # copy legacy/build/pdf*.min.mjs, cmaps/, standard_fonts/, LICENSE
