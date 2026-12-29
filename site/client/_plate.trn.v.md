# redstart_site_client

Pure-Terrane, Z3-verified browser WebAssembly controller (`Only: alloc, dom`) powering all
client-side interactivity on **`redstart.westness.cc`** via `ext/browser/{js,dom,ux,device,storage}`
and `wasm/terrane.boot.mjs` — zero hand-written UI JavaScript:
- System-aware dark/light theme switcher (`#theme-toggle`) with dark/light screenshot & lightbox image syncing
- Quick-install OS command tabs (`.install-tab`) and one-click clipboard copy (`#install-copy-btn`)
- Woodland horizon parallax (`[data-parallax]`) and right-edge trail rail scroll-spy (`[data-track-section]`)
- Contextual Feature Spotlight Web/Android/iOS platform switchers (`[data-platform-switcher]`)
- 3D Cover Flow screenshot carousel (tabs, buttons, scrubber, pointer drag, keyboard, wheel, `?slide=N`)
- Full-size screenshot zoom lightbox (`#lightbox`)

## Permissions
- Only: `alloc, dom`

## Dependencies
- `std/core` (allow: `pure`)
- `std/alloc` (allow: `alloc`)
- `ext/browser` (allow: `alloc, dom`)

## Entrypoint
- `main::mount`

## Limits
- Wasm size: <= 96 KB
- Memory: <= 4 MB
- Fuel: <= 5,000,000
- Max fn params: <= 10
- Max fn branches: <= 35
- Max file lines: <= 450
- Overflow: checked
