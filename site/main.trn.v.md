# redstart_site/main

Pure-Terrane Slipform + Tarmac static site builder CLI entrypoint for `redstart.westness.cc`.

Supports optional CLI flags:
- `--out <dir>` (output directory; defaults to `site/dist` when run from the repository root or
  `dist` when run from `site/`)

Renders `index.html`, `demos.html`, `privacy.html`, `sitemap.xml`, emits `wasm/terrane.boot.mjs`,
and copies static assets (`styles.css`, `tokens.css`, `robots.txt`, `og-image.png`) into the
output directory.

## Permissions
- Only: `alloc, io, fs`

## Dependencies
- `std` (allow: `alloc, io, fs`)
- `ext/browser` (allow: `alloc`)

## Limits
- Wasm size: <= 512 KB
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
