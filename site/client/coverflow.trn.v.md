# redstart_site_client/coverflow

Core 3D Cover Flow rendering, discrete slide snapping (`go_to`), continuous drag/scrub
interpolation (`render_continuous`), and synchronized metadata/tab/scrubber UI updates.

## Permissions
- Only: `alloc, dom`

## Dependencies
- `std/core` (allow: `pure`)
- `std/alloc` (allow: `alloc`)
- `ext/browser` (allow: `alloc, dom`)

## Limits
- Wasm size: <= 48 KB
- Memory: <= 512 KB
- Fuel: <= 1,000,000
- Max fn params: <= 10
- Max fn branches: <= 35
- Max file lines: <= 450
- Overflow: checked

## Behavior

### `go_to(next_idx: int) -> unit`

Snaps the Cover Flow carousel to `next_idx` (wrapped circularly), clearing continuous inline
transforms and updating `data-pos`, `.is-active`, `aria-hidden`, tabs, ticks, caption, counter,
and scrubber.

- Unchecked: `browser DOM carousel host FFI`

### `render_continuous(pos_milli: int, circular: bool) -> unit`

Renders continuous 3D Cover Flow slide transforms at fractional position `pos_milli` (`1000 == 1.0`).

- Unchecked: `browser DOM carousel host FFI`
