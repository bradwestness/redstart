# redstart_site/main

Pure-Terrane Slipform + Tarmac static site builder CLI entrypoint for `redstart.westness.cc`.

Supports optional CLI flags:
- `--out <dir>` (output directory; defaults to `site/dist` when run from the repository root or
  `dist` when run from `site/`)
- `--serve` (after building and link-checking, launches Slipform's zero-Node live-reload preview
  server on `127.0.0.1:<port>`)
- `--port <N>` (preview server port when `--serve` is set; defaults to `8080`)

Renders `index.html`, `demos.html`, `privacy.html`, `sitemap.xml`, audits all internal links and
`#anchor` fragments via `ext/slipform/site_index::ssg_check_links`, emits `wasm/terrane.boot.mjs`,
and copies static assets (`styles.css`, `tokens.css`, `robots.txt`, `og-image.png`) into the
output directory.

## Permissions
- Only: `alloc, async, clock, fs, io, net, rng`

## Dependencies
- `std` (allow: `alloc, async, clock, fs, io, net, rng`)
- `ext/browser` (allow: `alloc`)
- `ext/slipform` (allow: `alloc, async, clock, fs, io, net, rng`)

## Limits
- Wasm size: <= 768 KB
- Memory: <= 32 MB
- Fuel: <= 200,000,000
- Max fn params: <= 10
- Max fn branches: <= 40
- Max file lines: <= 450
- Overflow: checked

## Behavior

### `main(args: string) -> int`

Builds the static site into `--out <dir>` (defaulting to `site/dist` or `dist`), returning `0` on
success or `1` on error.

- Returns `result == 0 or result == 1`
