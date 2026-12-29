#!/usr/bin/env bash

resolve_release_repo() {
  if [[ -n "${RELEASE_REPO:-}" ]]; then
    printf '%s' "${RELEASE_REPO}"
    return 0
  fi
  if [[ -n "${GITHUB_REPOSITORY:-}" ]]; then
    printf '%s' "${GITHUB_REPOSITORY}"
    return 0
  fi
  if [[ -n "${GH_REPO:-}" ]]; then
    printf '%s' "${GH_REPO}"
    return 0
  fi
  if git rev-parse --is-inside-work-tree &>/dev/null; then
    local url remote_slug
    url=$(git remote get-url origin 2>/dev/null || true)
    if [[ -n "${url}" ]]; then
      remote_slug=$(
        printf '%s' "${url}" | sed -E 's#^(git@github.com:|https://github.com/)##; s#\.git$##'
      )
      if [[ "${remote_slug}" == */* ]]; then
        printf '%s' "${remote_slug}"
        return 0
      fi
    fi
  fi
  printf '%s' 'velos-io/dusky'
}

resolve_release_homepage() {
  local repo
  repo="$(resolve_release_repo)"
  printf 'https://github.com/%s' "${repo}"
}