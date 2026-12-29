# redstart_site_client/theme

Theme toggle controller (`ext/browser/ux::mount_theme_toggle`) plus automatic dark/light
screenshot (`img[data-src-dark][data-src-light]`) and open lightbox image synchronization.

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

### `sync_theme_images() -> unit`

Updates every `img[data-src-dark][data-src-light]` (and any open `#lightbox` image backed by a
themed source image) to match the effective `"light"` or `"dark"` theme.

- Unchecked: `browser DOM and matchMedia host FFI`

### `mount_theme() -> unit`

Mounts `ext/browser/ux::mount_theme_toggle` on `#theme-toggle` with `follow_system = true`,
syncs themed screenshots on mount, toggle click, and OS color-scheme changes.

- Unchecked: `browser DOM, matchMedia, and localStorage host FFI`
