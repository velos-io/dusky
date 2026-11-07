## Summary
- Describe the behaviour changed and why.
- Reference related issue(s) or task code(s).

## Verification
- [ ] `make lint` (`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets --all-features -- -D warnings`)
- [ ] `cargo test --workspace --all-targets --all-features`
- [ ] Relevant `tests/test_*.sh` smoke tests
- [ ] Documentation updated (`README.md` / `docs/user-guide.html`) if user-facing behaviour changed
