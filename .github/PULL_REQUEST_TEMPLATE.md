## Summary

<!-- Concise summary of what changed and why. -->

## Verification

- [ ] `./scripts/check-file-sizes.sh` passes
- [ ] Rust checks (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) pass
- [ ] TypeScript checks (`(cd crates/redstart-server && deno task fmt:check && deno task lint && deno task check && deno task test)`) pass (if Web UI changed)
- [ ] Android checks (`./android/gradlew -p android detekt testDebugUnitTest assembleDebug`) pass (if Android changed)
- [ ] Web UI ↔ Android parity maintained where applicable, and `CHANGELOG.md` / `ROADMAP.md` updated if notable
