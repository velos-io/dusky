#!/usr/bin/env bash
# test_brewtap_packaging.sh — Verifies standalone Homebrew binary packaging and formula generation.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

pass_count=0
fail_count=0

assert_eq() {
  local expected="$1" actual="$2" desc="$3"
  if [[ "${expected}" == "${actual}" ]]; then
    printf '  \033[0;32m✓ %s\033[0m\n' "${desc}"
    pass_count=$((pass_count + 1))
  else
    printf '  \033[0;31m✗ %s (expected "%s", got "%s")\033[0m\n' "${desc}" "${expected}" "${actual}"
    fail_count=$((fail_count + 1))
  fi
}

assert_status() {
  local expected="$1" actual="$2" desc="$3"
  if [[ "${expected}" -eq "${actual}" ]]; then
    printf '  \033[0;32m✓ %s (exit code %s)\033[0m\n' "${desc}" "${actual}"
    pass_count=$((pass_count + 1))
  else
    printf '  \033[0;31m✗ %s (expected exit %s, got %s)\033[0m\n' "${desc}" "${expected}" "${actual}"
    fail_count=$((fail_count + 1))
  fi
}

printf '\nRunning tests for Homebrew tap standalone packaging...\n\n'

tmp_dir=$(mktemp -d)
original_formula=""
if [[ -f "${REPO_ROOT}/Formula/dusky.rb" ]]; then
  original_formula=$(cat "${REPO_ROOT}/Formula/dusky.rb")
fi
original_checksums=""
if [[ -f "${REPO_ROOT}/dist/checksums.txt" ]]; then
  original_checksums=$(cat "${REPO_ROOT}/dist/checksums.txt")
fi
original_cargo_toml=$(cat "${REPO_ROOT}/Cargo.toml")
original_cargo_lock=""
if [[ -f "${REPO_ROOT}/Cargo.lock" ]]; then
  original_cargo_lock=$(cat "${REPO_ROOT}/Cargo.lock")
fi

cleanup() {
  rm -rf "${tmp_dir}"
  rm -f "${REPO_ROOT}/dist/dusky-v${version:-unknown}-test-target.tar.gz" "${REPO_ROOT}/dist/checksums-test-target.txt"
  if [[ -n "${original_checksums}" ]]; then
    printf "%s\n" "${original_checksums}" > "${REPO_ROOT}/dist/checksums.txt"
  else
    rm -f "${REPO_ROOT}/dist/checksums.txt"
  fi
  if [[ -n "${original_formula}" ]]; then
    printf "%s\n" "${original_formula}" > "${REPO_ROOT}/Formula/dusky.rb"
  fi
  printf "%s\n" "${original_cargo_toml}" > "${REPO_ROOT}/Cargo.toml"
  if [[ -n "${original_cargo_lock}" ]]; then
    printf "%s\n" "${original_cargo_lock}" > "${REPO_ROOT}/Cargo.lock"
  fi
}
trap cleanup EXIT

# Test 1: Package release execution
(
  cd "${REPO_ROOT}"
  TARGET="test-target" DUSKY_BIN="${REPO_ROOT}/target/release/dusky" ./scripts/package-release.sh >/dev/null
)
assert_status 0 $? "package-release.sh executes cleanly"

# Test 2: Tarball contains exclusively the dusky binary
version=$(grep -m1 '^version' "${REPO_ROOT}/Cargo.toml" | tr -d ' "' | cut -d'=' -f2)
tarball="${REPO_ROOT}/dist/dusky-v${version}-test-target.tar.gz"
[[ -f "${tarball}" ]]
assert_status 0 $? "Release archive exists at expected path"

file_list=$(tar -tf "${tarball}")
assert_eq "dusky" "${file_list}" "Tarball contains strictly the dusky executable and nothing else"
python3 - "${tarball}" <<'PYTEST'
import sys
import tarfile
with tarfile.open(sys.argv[1]) as archive:
    assert archive.getnames() == ["dusky"], archive.getnames()
PYTEST
assert_status 0 $? "Archive has no hidden macOS metadata members"


# Test 3: Checksum manifest validity
checksum_file="${REPO_ROOT}/dist/checksums.txt"
[[ -f "${checksum_file}" ]]
assert_status 0 $? "Checksum manifest dist/checksums.txt exists"

calculated_sha=$(shasum -a 256 "${tarball}" | awk '{print $1}')
manifest_sha=$(grep "dusky-v${version}-test-target.tar.gz" "${checksum_file}" | awk '{print $1}')
assert_eq "${calculated_sha}" "${manifest_sha}" "Manifest SHA-256 matches calculated archive digest"

# Test 4: Homebrew Formula verification
formula_file="${REPO_ROOT}/Formula/dusky.rb"
[[ -f "${formula_file}" ]]
assert_status 0 $? "Formula file Formula/dusky.rb was generated"

formula_content=$(cat "${formula_file}")
grep -q "class Dusky < Formula" <<< "${formula_content}"
assert_status 0 $? "Formula defines Dusky class"

grep -q 'homepage "https://github.com/velos-io/dusky"' <<< "${formula_content}"
assert_status 0 $? "Formula homepage targets velos-io/dusky"

grep -q 'bin.install "dusky"' <<< "${formula_content}"
assert_status 0 $? "Formula installs solely dusky binary"

# Test 5: Multi-variation formula resolution with distinct hashes
mock_arm_mac_sha="1111111111111111111111111111111111111111111111111111111111111111"
mock_intel_mac_sha="2222222222222222222222222222222222222222222222222222222222222222"
mock_linux_x86_sha="3333333333333333333333333333333333333333333333333333333333333333"
mock_linux_arm_sha="4444444444444444444444444444444444444444444444444444444444444444"

(
  cd "${REPO_ROOT}"
  SHA_MACOS_ARM="${mock_arm_mac_sha}" \
  SHA_MACOS_INTEL="${mock_intel_mac_sha}" \
  SHA_LINUX_X86="${mock_linux_x86_sha}" \
  SHA_LINUX_ARM="${mock_linux_arm_sha}" \
  ./scripts/generate-formula.sh >/dev/null
)

multi_content=$(cat "${formula_file}")
grep -q "${mock_arm_mac_sha}" <<< "${multi_content}"
assert_status 0 $? "Formula populates macOS Apple Silicon digest"

grep -q "${mock_intel_mac_sha}" <<< "${multi_content}"
assert_status 0 $? "Formula populates macOS Intel digest"

grep -q "${mock_linux_x86_sha}" <<< "${multi_content}"
assert_status 0 $? "Formula populates Linux x86_64 digest"

grep -q "${mock_linux_arm_sha}" <<< "${multi_content}"
assert_status 0 $? "Formula populates Linux ARM64 digest"

# Test 6: publish-release.sh with NO_PUSH=1 exits cleanly
(
  cd "${REPO_ROOT}"
  NO_PUSH=1 ./scripts/publish-release.sh >/dev/null
)
assert_status 0 $? "publish-release.sh respects NO_PUSH=1"

# Test 7: publish-release.sh executes gh CLI release and api sync
mock_bin_dir="${tmp_dir}/bin"
mkdir -p "${mock_bin_dir}"
mock_gh_log="${tmp_dir}/gh_calls.log"

cat > "${mock_bin_dir}/gh" <<EOF
#!/usr/bin/env bash
echo "\$*" >> "${mock_gh_log}"
echo "GH_TOKEN=\${GH_TOKEN:-}" >> "${mock_gh_log}"
if [[ "\$1" == "repo" && "\$2" == "view" ]]; then
  exit 0
fi
if [[ "\$1" == "release" && "\$2" == "view" ]]; then
  exit 0
fi
if [[ "\$1" == "api" ]]; then
  exit 0
fi
exit 0
EOF
chmod +x "${mock_bin_dir}/gh"

(
  cd "${REPO_ROOT}"
  PATH="${mock_bin_dir}:${PATH}" \
  RELEASE_REPO="mock-org/mock-release" \
  TAP_REPO="mock-org/mock-tap" \
  VELOS_GITHUB_TOKEN="velos-secret-token" \
  NO_COMMIT=1 \
  ./scripts/publish-release.sh >/dev/null
)
assert_status 0 $? "publish-release.sh succeeds with authenticated gh"

grep -q "GH_TOKEN=velos-secret-token" "${mock_gh_log}"
assert_status 0 $? "publish-release.sh exports VELOS_GITHUB_TOKEN to GH_TOKEN"

grep -q "release upload v${version} .* --repo mock-org/mock-release" "${mock_gh_log}"
assert_status 0 $? "publish-release.sh uploads release assets to RELEASE_REPO"

grep -q "repos/mock-org/mock-tap/contents/Formula/dusky.rb" "${mock_gh_log}"
assert_status 0 $? "publish-release.sh syncs Formula/dusky.rb to TAP_REPO"

# Test 8: bump-version.sh patch increment
bump_test_dir="${tmp_dir}/bump_test"
mkdir -p "${bump_test_dir}/scripts"
cp "${REPO_ROOT}/scripts/bump-version.sh" "${bump_test_dir}/scripts/"
cat > "${bump_test_dir}/Cargo.toml" <<'EOF'
[workspace.package]
version = "0.1.0"
edition = "2021"
EOF

(
  cd "${bump_test_dir}"
  ./scripts/bump-version.sh >/dev/null
)
assert_status 0 $? "bump-version.sh executes patch bump"

bumped_version=$(grep -m1 '^version' "${bump_test_dir}/Cargo.toml" | cut -d'"' -f2)
assert_eq "0.1.1" "${bumped_version}" "Default bump increments patch version to 0.1.1"

# Test 9: bump-version.sh minor increment
(
  cd "${bump_test_dir}"
  BUMP="minor" ./scripts/bump-version.sh >/dev/null
)
bumped_version=$(grep -m1 '^version' "${bump_test_dir}/Cargo.toml" | cut -d'"' -f2)
assert_eq "0.2.0" "${bumped_version}" "BUMP=minor increments minor version to 0.2.0"

# Test 10: bump-version.sh major increment
(
  cd "${bump_test_dir}"
  BUMP="major" ./scripts/bump-version.sh >/dev/null
)
bumped_version=$(grep -m1 '^version' "${bump_test_dir}/Cargo.toml" | cut -d'"' -f2)
assert_eq "1.0.0" "${bumped_version}" "BUMP=major increments major version to 1.0.0"

# Test 11: bump-version.sh explicit target version
(
  cd "${bump_test_dir}"
  VERSION="3.4.5" ./scripts/bump-version.sh >/dev/null
)
bumped_version=$(grep -m1 '^version' "${bump_test_dir}/Cargo.toml" | cut -d'"' -f2)
assert_eq "3.4.5" "${bumped_version}" "Explicit VERSION overrides semver to 3.4.5"

# Test 12: bump-version.sh respects NO_BUMP=1
(
  cd "${bump_test_dir}"
  NO_BUMP=1 ./scripts/bump-version.sh >/dev/null
)
bumped_version=$(grep -m1 '^version' "${bump_test_dir}/Cargo.toml" | cut -d'"' -f2)
assert_eq "3.4.5" "${bumped_version}" "NO_BUMP=1 preserves version without modification"

# Missing platform archives must never inherit another architecture's checksum.
formula_fixture="${tmp_dir}/formula_fixture"
mkdir -p "${formula_fixture}/scripts" "${formula_fixture}/dist"
cp "${REPO_ROOT}/scripts/generate-formula.sh" "${formula_fixture}/scripts/"
printf '[workspace.package]\nversion = "1.0.0"\n' > "${formula_fixture}/Cargo.toml"
printf '%s  dusky-v1.0.0-aarch64-apple-darwin.tar.gz\n' "${mock_arm_mac_sha}" > "${formula_fixture}/dist/checksums.txt"
printf '%s  dusky-v0.9.0-x86_64-apple-darwin.tar.gz\n' "${mock_intel_mac_sha}" > "${formula_fixture}/dist/checksums-x86_64-apple-darwin.txt"
SHA256="${mock_arm_mac_sha}" bash "${formula_fixture}/scripts/generate-formula.sh" >/dev/null
fixture_formula=$(cat "${formula_fixture}/Formula/dusky.rb")
assert_eq "1" "$(grep -c 'sha256 ' <<< "${fixture_formula}")" "Only a verified architecture gets a checksum"
assert_eq "3" "$(grep -c 'No Dusky binary is published' <<< "${fixture_formula}")" "Missing and stale platform archives are explicitly unavailable"

printf '\nSummary: %d passed, %d failed.\n\n' "${pass_count}" "${fail_count}"

if (( fail_count > 0 )); then
  exit 1
fi

