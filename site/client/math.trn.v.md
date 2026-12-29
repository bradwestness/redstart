# redstart_site_client/math

Pure, Z3-verified fixed-point math, query parsing, and CSS transform formatters for
`redstart.westness.cc` (zero floating-point, pure linear integer arithmetic).

## Permissions
- Only: `alloc`

## Dependencies
- `std/core` (allow: `pure`)
- `std/alloc` (allow: `alloc`)

## Limits
- Wasm size: <= 32 KB
- Memory: <= 512 KB
- Fuel: <= 1,000,000
- Max fn params: <= 10
- Max fn branches: <= 35
- Max file lines: <= 450
- Overflow: checked

## Behavior

### `bytes_eq(a: bytes, b: bytes) -> bool`

Returns `true` iff `a` and `b` have identical length and byte contents.

| a | b | returns |
| --- | --- | --- |
| "light" | "light" | true |
| "light" | "dark" | false |
| "" | "" | true |

### `clamp_i64(v: int, lo: int, hi: int) -> int`

Clamps `v` into `[lo, hi]`.

- Given `lo <= hi`
- Returns `result >= lo and result <= hi`

| v | lo | hi | returns |
| --- | --- | --- | --- |
| -5 | 0 | 10 | 0 |
| 5 | 0 | 10 | 5 |
| 25 | 0 | 10 | 10 |

### `wrap_index(n: int, total: int) -> int`

Wraps arbitrary integer index `n` into `[0, total - 1]`.

- Given `total >= 1 and total <= 1000`
- Returns `result >= 0 and result < total`

| n | total | returns |
| --- | --- | --- |
| 0 | 12 | 0 |
| -1 | 12 | 11 |
| 13 | 12 | 1 |
| -13 | 12 | 11 |

### `signed_offset_int(i: int, active: int, total: int) -> int`

Computes shortest circular signed offset from `active` to `i` on a ring of size `total`.

- Given `total >= 1 and total <= 1000 and i >= 0 and i < total and active >= 0 and active < total`
- Returns `result >= -total and result <= total`

| i | active | total | returns |
| --- | --- | --- | --- |
| 0 | 0 | 12 | 0 |
| 11 | 0 | 12 | -1 |
| 0 | 11 | 12 | 1 |
| 6 | 0 | 12 | 6 |

### `signed_offset_milli(i_milli: int, pos_milli: int, total_milli: int) -> int`

Computes shortest circular signed offset in milli-units (`1000 == 1.0`).

- Given `total_milli >= 1000 and total_milli <= 1000000 and i_milli >= -10000000 and i_milli <= 10000000 and pos_milli >= -10000000 and pos_milli <= 10000000`
- Returns `result >= -total_milli and result <= total_milli`

| i_milli | pos_milli | total_milli | returns |
| --- | --- | --- | --- |
| 0 | 0 | 12000 | 0 |
| 11000 | 0 | 12000 | -1000 |
| 0 | 11500 | 12000 | 500 |

### `round_milli(v_milli: int) -> int`

Rounds milli-units (`1000 == 1.0`) to the nearest integer (half towards +infinity).

- Given `v_milli >= -100000000 and v_milli <= 100000000`

| v_milli | returns |
| --- | --- |
| 0 | 0 |
| 499 | 0 |
| 500 | 1 |
| 2600 | 3 |
| -400 | 0 |
| -600 | -1 |

### `parse_milli(s: bytes) -> int`

Parses an optional-sign decimal string into milli-units (`"0.18"` -> `180`, `"3.45"` -> `3450`),
returning `-999999999` on empty or invalid input.

| s | returns |
| --- | --- |
| "0.18" | 180 |
| "3.45" | 3450 |
| "-1.2" | -1200 |
| "11" | 11000 |
| "" | -999999999 |

### `parse_query_slide(search: bytes) -> int`

Extracts integer `slide` parameter from a URL search string (e.g. `"?slide=4"`), returning `0`
when absent or invalid.

| search | returns |
| --- | --- |
| "" | 0 |
| "?slide=4" | 4 |
| "?foo=1&slide=9&bar=2" | 9 |
| "?slide=-2" | -2 |
| "?slide=abc" | 0 |

### `format_fixed(val: int, decimals: int) -> bytes`

Formats scaled integer `val` with `decimals` (`1`, `2`, or `3`) fractional digits.

- Given `decimals >= 1 and decimals <= 3 and val >= -100000000 and val <= 100000000`
- Returns `len(result) >= 3`

| val | decimals | returns |
| --- | --- | --- |
| 144 | 1 | "14.4" |
| -3800 | 2 | "-38.00" |
| 780 | 3 | "0.780" |
| 0 | 2 | "0.00" |

### `format_parallax_transform(scroll_y: int, speed_milli: int) -> bytes`

Formats `translate3d(0, XX.Xpx, 0)` matching `clamp(scrollY * speed * 0.16, 0, 22).toFixed(1)`.

- Returns `len(result) >= 18`

| scroll_y | speed_milli | returns |
| --- | --- | --- |
| 0 | 180 | "translate3d(0, 0.0px, 0)" |
| 500 | 180 | "translate3d(0, 14.4px, 0)" |
| 2000 | 240 | "translate3d(0, 22.0px, 0)" |

### `format_coverflow_transform(d_milli: int, is_compact: bool) -> bytes`

Computes the continuous 3D CSS transform for a Cover Flow slide at signed offset `d_milli`.

- Given `d_milli >= -1000000 and d_milli <= 1000000`
- Returns `len(result) >= 24`

### `format_coverflow_opacity(d_milli: int, is_compact: bool) -> bytes`

Computes the 3-decimal CSS opacity string for a Cover Flow slide at signed offset `d_milli`.

- Given `d_milli >= -1000000 and d_milli <= 1000000`
- Returns `len(result) >= 5`

| d_milli | is_compact | returns |
| --- | --- | --- |
| 0 | false | "1.000" |
| 1000 | false | "0.780" |
| 2000 | false | "0.360" |
| 2000 | true | "0.000" |

### `format_coverflow_brightness(d_milli: int) -> bytes`

Computes the CSS `brightness(0.xxx)` filter string for a Cover Flow slide at signed offset `d_milli`.

- Given `d_milli >= -1000000 and d_milli <= 1000000`
- Returns `len(result) >= 17`

| d_milli | returns |
| --- | --- |
| 0 | "brightness(1.000)" |
| 1000 | "brightness(0.760)" |
| 2500 | "brightness(0.560)" |

### `coverflow_z_index(d_milli: int) -> int`

Computes z-index `max(1, round(30 - |d| * 10))` for a Cover Flow slide.

- Given `d_milli >= -1000000 and d_milli <= 1000000`
- Returns `result >= 1 and result <= 30`

| d_milli | returns |
| --- | --- |
| 0 | 30 |
| 1000 | 20 |
| 3500 | 1 |
