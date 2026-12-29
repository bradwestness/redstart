# redstart_site_client/main

Pure-Terrane browser WebAssembly entrypoint (`Only: alloc, dom`) replacing `site/site.js` for
`redstart.westness.cc`.

## Permissions
- Only: `alloc, dom`

## Dependencies
- `std/core` (allow: `pure`)
- `std/alloc` (allow: `alloc`)
- `ext/browser` (allow: `alloc, dom`)

## Limits
- Wasm size: <= 96 KB
- Memory: <= 4 MB
- Fuel: <= 5,000,000
- Max fn params: <= 10
- Max fn branches: <= 35
- Max file lines: <= 450
- Overflow: checked

## Behavior

### `mount() -> unit`

Mounts all Redstart project site controllers: theme toggle & dark/light screenshot sync, install OS
tabs & clipboard copy, hero parallax & trail rail scroll-spy, feature spotlight platform switchers,
screenshot zoom lightbox, and 3D Cover Flow showcase carousel.

- Unchecked: `browser DOM event listeners and host FFI`
