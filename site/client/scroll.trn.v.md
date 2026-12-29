# redstart_site_client/scroll

Restrained woodland horizon parallax (`[data-parallax]`) and right-edge trail rail scroll-spy
(`[data-track-section]`, `.trail-stop`, `#trail-progress`) controller with `requestAnimationFrame`
coalescing and `prefers-reduced-motion: reduce` support.

## Permissions
- Only: `alloc, dom`

## Dependencies
- `std/core` (allow: `pure`)
- `std/alloc` (allow: `alloc`)
- `ext/browser` (allow: `alloc, dom`)

## Limits
- Wasm size: <= 32 KB
- Memory: <= 512 KB
- Fuel: <= 1,000,000
- Max fn params: <= 10
- Max fn branches: <= 35
- Max file lines: <= 450
- Overflow: checked

## Behavior

### `mount_scroll() -> unit`

Wires passive `scroll`/`resize` listeners and `prefers-reduced-motion` updates for the trail rail
progress bar, active section scroll-spy, and hero treeline parallax layers.

- Unchecked: `browser DOM scroll, rAF, and matchMedia host FFI`
