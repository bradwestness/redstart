# redstart_site_client/platforms

Contextual Feature Spotlight platform switchers (`[data-platform-switcher]`, `[data-platform-tab]`,
`[data-platform-panel]`) for Web / Android / iOS previews with click and ArrowLeft/ArrowRight
keyboard navigation.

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

### `mount_platforms() -> unit`

Wires click and ArrowLeft/ArrowRight keyboard handlers on all `[data-platform-switcher]` groups.

- Unchecked: `browser DOM tablist host FFI`
