use std::time::Instant;

use super::compute_unified_diff_intraline;
use crate::highlight::highlight_unified_diff;

#[test]
fn highlights_changed_word_in_paired_replacement_lines_with_utf16_shift() {
    let diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -1,3 +1,3 @@\n",
        " fn demo() {\n",
        "-    let count = old_value + 1;\n",
        "+    let count = new_value + 1;\n",
        " }\n",
    );
    let hl = highlight_unified_diff(Some("src/lib.rs"), diff);
    assert_eq!(hl.intraline.len(), hl.lines.len());
    // Line index 5 is `-    let count = old_value + 1;` -> `old_value` starts at 1 + 16 = 17, len 9.
    assert_eq!(hl.intraline[5], vec![[17, 9]]);
    // Line index 6 is `+    let count = new_value + 1;` -> `new_value` starts at 1 + 16 = 17, len 9.
    assert_eq!(hl.intraline[6], vec![[17, 9]]);
    assert_eq!(hl.intraline[4], Vec::<[u32; 2]>::new());
}

#[test]
fn omits_intraline_for_completely_unrelated_rewrites_and_pure_additions() {
    let pure_add = concat!(
        "diff --git a/a.rs b/a.rs\n",
        "@@ -1,1 +1,2 @@\n",
        " let a = 1;\n",
        "+let b = 2;\n",
    );
    let lines: Vec<&str> = pure_add.lines().collect();
    assert_eq!(
        compute_unified_diff_intraline(&lines),
        Vec::<Vec<[u32; 2]>>::new()
    );

    let unrelated = concat!(
        "diff --git a/a.rs b/a.rs\n",
        "@@ -1,1 +1,1 @@\n",
        "-alpha beta gamma delta\n",
        "+one two three four\n",
    );
    let lines2: Vec<&str> = unrelated.lines().collect();
    assert_eq!(
        compute_unified_diff_intraline(&lines2),
        Vec::<Vec<[u32; 2]>>::new()
    );
}

#[test]
fn handles_utf16_surrogate_pairs_and_unequal_block_pairing() {
    let diff = concat!(
        "diff --git a/msg.txt b/msg.txt\n",
        "@@ -1,2 +1,3 @@\n",
        "-let label = \"🚀 old\";\n",
        "-let keep = same_fn(1);\n",
        "+// inserted comment line\n",
        "+let label = \"🚀 new\";\n",
        "+let keep = same_fn(2);\n",
    );
    let lines: Vec<&str> = diff.lines().collect();
    let intra = compute_unified_diff_intraline(&lines);
    assert_eq!(intra.len(), lines.len());
    // `let label = "🚀 ` is 13 ASCII + 2 UTF-16 units for 🚀 + 1 space = 16, plus +1 diff sign = 17.
    assert_eq!(intra[2], vec![[17, 3]]);
    assert_eq!(
        intra[4],
        Vec::<[u32; 2]>::new(),
        "inserted unrelated comment stays unhighlighted"
    );
    assert_eq!(intra[5], vec![[17, 3]]);
    assert_eq!(intra[3], vec![[20, 1]]);
    assert_eq!(intra[6], vec![[20, 1]]);
}

#[test]
fn worst_case_unequal_punctuation_block_stays_bounded() {
    let del_line = format!("-{}", "!".repeat(1_023));
    let add_line = format!("+{}", "?".repeat(1_023));
    let mut owned = Vec::with_capacity(2 + 64 + 63);
    owned.push("diff --git a/dense.txt b/dense.txt".to_owned());
    owned.push("@@ -1,64 +1,63 @@".to_owned());
    for _ in 0..64 {
        owned.push(del_line.clone());
    }
    for _ in 0..63 {
        owned.push(add_line.clone());
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    let start = Instant::now();
    let intra = compute_unified_diff_intraline(&refs);
    let elapsed = start.elapsed();
    assert_eq!(intra, Vec::<Vec<[u32; 2]>>::new());
    assert!(
        elapsed.as_secs() < 2,
        "worst-case 64x63 punctuation block took too long: {elapsed:?}"
    );
}
