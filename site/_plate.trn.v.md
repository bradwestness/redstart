# redstart_site

Pure-Terrane static site generator for **[redstart.westness.cc](https://redstart.westness.cc)**
powered by **Slipform**, **Tarmac** (`views/*.trn.{html,xml}`), and a pure-Terrane browser
WebAssembly controller (`client/`, `Only: alloc, dom`) — zero hand-written UI JavaScript.

## Permissions
- Only: `alloc, io, fs, dom`

## Dependencies
- `std` (allow: `alloc, io, fs`)
- `ext/browser` (allow: `alloc, dom`)

## Entrypoint
- `main`

## Limits
- Wasm size: <= 512 KB
- Memory: <= 32 MB
- Fuel: <= 200,000,000
- Max fn params: <= 10
- Max fn branches: <= 40
- Max file lines: <= 450
- Overflow: checked
