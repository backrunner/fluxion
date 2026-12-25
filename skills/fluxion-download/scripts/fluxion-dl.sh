#!/usr/bin/env bash
set -euo pipefail

resolve_fluxion() {
  if [[ -n "${FLUXION_BIN:-}" && -x "${FLUXION_BIN}" ]]; then
    printf '%s\n' "${FLUXION_BIN}"
    return 0
  fi
  if command -v fluxion >/dev/null 2>&1; then
    command -v fluxion
    return 0
  fi
  local script_dir repo_root
  script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  repo_root="$(cd "${script_dir}/../../.." 2>/dev/null && pwd || true)"

  local candidates=(
    "/Applications/Fluxion.app/Contents/MacOS/fluxion"
    "${HOME}/Applications/Fluxion.app/Contents/MacOS/fluxion"
    "${HOME}/.cargo/bin/fluxion"
    "${HOME}/.local/bin/fluxion"
  )
  if [[ -n "${repo_root}" ]]; then
    candidates+=(
      "${repo_root}/target/release/fluxion"
      "${repo_root}/target/debug/fluxion"
    )
    if command -v cargo >/dev/null 2>&1 && [[ -f "${repo_root}/Cargo.toml" ]]; then
      local cargo_target
      cargo_target="$(cargo metadata --no-deps --format-version 1 --manifest-path "${repo_root}/Cargo.toml" 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
      if [[ -n "${cargo_target}" ]]; then
        candidates+=(
          "${cargo_target}/release/fluxion"
          "${cargo_target}/debug/fluxion"
        )
      fi
    fi
  fi

  local candidate
  for candidate in "${candidates[@]}"; do
    if [[ -x "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done
  return 1
}

if ! FLUXION_EXE="$(resolve_fluxion)"; then
  echo "error: could not locate 'fluxion' binary." >&2
  echo "Install Fluxion.app into /Applications or build with: cargo build --release -p fluxion-cli --bins" >&2
  exit 127
fi

exec "${FLUXION_EXE}" download "$@"
