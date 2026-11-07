.PHONY: build test lint clean dist bump-version

RELEASE_BIN := target/release/dusky

bump-version:
	@bash scripts/bump-version.sh

build:
	cargo build --release -p dusky-cli
	@printf 'Built release binary: %s\n' "$(RELEASE_BIN)"

dist: bump-version build
	@bash scripts/package-release.sh
	@bash scripts/publish-release.sh

test:
	cargo test --workspace --all-targets --all-features
	@for t in tests/test_*.sh; do bash "$$t" || exit 1; done

lint:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets --all-features -- -D warnings

clean:
	cargo clean
