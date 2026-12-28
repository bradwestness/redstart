use crate::highlight::{fold_kind, highlight_source, highlight_unified_diff, token_kind};

fn find_span_kind(line: &str, spans: &[[u32; 3]], needle: &str) -> Option<u32> {
    let byte_start = line.find(needle)?;
    let u16_start = u32::try_from(line[..byte_start].encode_utf16().count()).ok()?;
    let u16_len = u32::try_from(needle.encode_utf16().count()).ok()?;
    spans
        .iter()
        .find(|sp| sp[0] <= u16_start && sp[0].saturating_add(sp[1]) >= u16_start + u16_len)
        .map(|sp| sp[2])
}

#[test]
fn highlights_terrane_ir_declarations_contracts_and_folds() {
    let src = "\
; Terrane module comment
(module std/math
  (use std/core as core)
  (use std/mem as mem)
  (use std/io as io)
  (const MAX_VAL 42)
  (fn clamp
    (params (val x i64) (val hi i64))
    (eff)
    (req (ge hi 0))
    (ens (le result hi))
    (ret i64)
    (body
      (let msg \"ok\")
      (let v (call core::min x hi))
      (ret ?todo_hole))))";

    let hl = highlight_source(None, Some("plates/std/.trn/math.trn"), src);
    assert_eq!(hl.language, "Terrane");

    let lines: Vec<&str> = src.lines().collect();
    assert_eq!(
        find_span_kind(lines[0], &hl.lines[0], "; Terrane"),
        Some(token_kind::COMMENT)
    );
    assert_eq!(
        find_span_kind(lines[1], &hl.lines[1], "module"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[1], &hl.lines[1], "std/math"),
        Some(token_kind::TYPE)
    );
    assert_eq!(
        find_span_kind(lines[2], &hl.lines[2], "use"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[2], &hl.lines[2], "as"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[5], &hl.lines[5], "MAX_VAL"),
        Some(token_kind::PROPERTY)
    );
    assert_eq!(
        find_span_kind(lines[5], &hl.lines[5], "42"),
        Some(token_kind::NUMBER)
    );
    assert_eq!(
        find_span_kind(lines[6], &hl.lines[6], "clamp"),
        Some(token_kind::FUNCTION)
    );
    assert_eq!(
        find_span_kind(lines[7], &hl.lines[7], "i64"),
        Some(token_kind::TYPE)
    );
    assert_eq!(
        find_span_kind(lines[9], &hl.lines[9], "req"),
        Some(token_kind::ANNOTATION)
    );
    assert_eq!(
        find_span_kind(lines[9], &hl.lines[9], "ge"),
        Some(token_kind::OPERATOR)
    );
    assert_eq!(
        find_span_kind(lines[13], &hl.lines[13], "\"ok\""),
        Some(token_kind::STRING)
    );
    assert_eq!(
        find_span_kind(lines[14], &hl.lines[14], "core"),
        Some(token_kind::TYPE)
    );
    assert_eq!(
        find_span_kind(lines[14], &hl.lines[14], "min"),
        Some(token_kind::FUNCTION)
    );
    assert_eq!(
        find_span_kind(lines[15], &hl.lines[15], "?todo_hole"),
        Some(token_kind::ANNOTATION)
    );
    assert!(
        hl.folds.iter().any(|f| f[2] == fold_kind::IMPORTS),
        "expected consecutive (use ...) lines to fold as IMPORTS: {:?}",
        hl.folds
    );
    assert!(
        hl.folds.iter().any(|f| f[2] == fold_kind::REGION),
        "expected S-expression blocks to fold as REGION: {:?}",
        hl.folds
    );
}

#[test]
fn highlights_terrane_spec_and_embedded_trn_fences() {
    let spec = "\
# std/math

## Permissions
- Only: `pure`
- Max fn lines: 80

## Behavior

### `clamp(x: i64, hi: i64) -> i64`
- Given: `hi >= 0`
- Returns: `result <= hi and result >= 0`

```trn
(fn clamp (params (val x i64)) (ret i64) (body (ret x)))
```";

    let hl = highlight_source(None, Some("plates/std/math.trn.v.md"), spec);
    assert_eq!(hl.language, "Terrane Spec");

    let lines: Vec<&str> = spec.lines().collect();
    assert_eq!(
        find_span_kind(lines[0], &hl.lines[0], "std/math"),
        Some(token_kind::TYPE)
    );
    assert_eq!(
        find_span_kind(lines[2], &hl.lines[2], "Permissions"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[3], &hl.lines[3], "Only:"),
        Some(token_kind::PROPERTY)
    );
    assert_eq!(
        find_span_kind(lines[3], &hl.lines[3], "pure"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[8], &hl.lines[8], "clamp"),
        Some(token_kind::FUNCTION)
    );
    assert_eq!(
        find_span_kind(lines[8], &hl.lines[8], "->"),
        Some(token_kind::OPERATOR)
    );
    assert_eq!(
        find_span_kind(lines[9], &hl.lines[9], "Given:"),
        Some(token_kind::ANNOTATION)
    );
    assert_eq!(
        find_span_kind(lines[10], &hl.lines[10], "result"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[13], &hl.lines[13], "fn"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(lines[13], &hl.lines[13], "clamp"),
        Some(token_kind::FUNCTION)
    );
    assert!(
        !hl.folds.is_empty(),
        "expected heading/fence folds in Terrane Spec"
    );
}

#[test]
fn highlights_terrane_unified_diff() {
    let diff = "\
diff --git a/plates/std/.trn/math.trn b/plates/std/.trn/math.trn
--- a/plates/std/.trn/math.trn
+++ b/plates/std/.trn/math.trn
@@ -1,2 +1,2 @@
 (module std/math
-  (const LIMIT 10))
+  (const LIMIT 20))";

    let hl = highlight_unified_diff(None, diff);
    assert_eq!(hl.language, "Terrane");
    let plus_line = "+  (const LIMIT 20))";
    assert_eq!(
        find_span_kind(plus_line, &hl.lines[6], "const"),
        Some(token_kind::KEYWORD)
    );
    assert_eq!(
        find_span_kind(plus_line, &hl.lines[6], "20"),
        Some(token_kind::NUMBER)
    );
}
