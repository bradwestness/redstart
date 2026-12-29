# redstart_site_client/install

Quick-install OS command tabs (`.install-tab`) and one-click clipboard copy button
(`#install-copy-btn`) controller.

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

### `mount_install() -> unit`

Wires click handlers on `.install-tab` buttons to switch active command text in `#install-cmd-code`
and wires `#install-copy-btn` to copy the command to the clipboard with 1600 ms `"Copied"` feedback.

- Unchecked: `browser DOM, Clipboard, and Timer host FFI`
