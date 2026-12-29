# redstart_site_client/coverflow_input

Interactive input wiring for the 3D Cover Flow carousel: slide clicks, tabs, prev/next buttons,
range scrubber, pointer drag with axis locking, keyboard ArrowLeft/ArrowRight, horizontal/Shift
wheel navigation, and `?slide=N` initial selection.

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

### `mount_coverflow() -> unit`

Mounts all Cover Flow event listeners on `#showcase-carousel` and initializes the starting slide
from `?slide=N` (default `0`).

- Unchecked: `browser DOM pointer, keyboard, wheel, and range input host FFI`
