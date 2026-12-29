# redstart_site_client/lightbox

Full-size screenshot zoom lightbox (`#lightbox`, `#lightbox-img`, `#lightbox-close`) supporting
click-to-open on `.zoomable` images, close button, backdrop click, Escape key, and live dark/light
theme image sync via `JS_STATE.activeLbSrcImg`.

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

### `open_lightbox(img: int) -> unit`

Opens `#lightbox` via `showModal()` displaying `img`'s `src` and `alt`, recording `img` on
`JS_STATE.activeLbSrcImg` for live theme switching.

- Unchecked: `browser DOM dialog host FFI`

### `mount_lightbox() -> unit`

Wires click handlers on spotlight/setup `.zoomable` images plus `#lightbox-close`, backdrop click,
and Escape key dismissal on `#lightbox`.

- Unchecked: `browser DOM dialog host FFI`
