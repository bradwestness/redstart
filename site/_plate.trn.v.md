# redstart_site

Pure-Terrane static site generator for **[redstart.westness.cc](https://redstart.westness.cc)**
powered by **Slipform**, **Tarmac** (`views/*.trn.{html,xml}`), and a pure-Terrane browser
WebAssembly controller (`client/`, `Only: alloc, dom`) — zero hand-written UI JavaScript.

## Permissions
- Only: `alloc, async, clock, fs, io, net, rng, dom`

## Dependencies
- `std` (allow: `alloc, async, clock, fs, io, net, rng`)
- `ext/browser` (allow: `alloc, dom`)
- `ext/slipform` (allow: `alloc, async, clock, fs, io, net, rng`)

## Entrypoint
- `main`

## Limits
- Wasm size: <= 768 KB
- Memory: <= 32 MB
- Fuel: <= 200,000,000
- Max fn params: <= 10
- Max fn branches: <= 40
- Max file lines: <= 450
- Overflow: checked
