#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../../.." 2>/dev/null && pwd || true)"

if [[ -n "${FLUXION_MCP_BIN:-}" && -x "${FLUXION_MCP_BIN}" ]]; then
  exec "${FLUXION_MCP_BIN}" "$@"
fi

if command -v fluxion-mcp >/dev/null 2>&1; then
  exec "$(command -v fluxion-mcp)" "$@"
fi

if command -v fluxion >/dev/null 2>&1; then
  exec "$(command -v fluxion)" mcp "$@"
fi

cargo_target=""
if [[ -n "${repo_root}" ]] && command -v cargo >/dev/null 2>&1 && [[ -f "${repo_root}/Cargo.toml" ]]; then
  cargo_target="$(cargo metadata --no-deps --format-version 1 --manifest-path "${repo_root}/Cargo.toml" 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
fi

mcp_candidates=(
  "/Applications/Fluxion.app/Contents/MacOS/fluxion-mcp"
  "${HOME}/Applications/Fluxion.app/Contents/MacOS/fluxion-mcp"
  "${HOME}/.cargo/bin/fluxion-mcp"
  "${HOME}/.local/bin/fluxion-mcp"
)
if [[ -n "${repo_root}" ]]; then
  mcp_candidates+=(
    "${repo_root}/target/release/fluxion-mcp"
    "${repo_root}/target/debug/fluxion-mcp"
  )
fi
if [[ -n "${cargo_target}" ]]; then
  mcp_candidates+=(
    "${cargo_target}/release/fluxion-mcp"
    "${cargo_target}/debug/fluxion-mcp"
  )
fi

for candidate in "${mcp_candidates[@]}"; do
  if [[ -x "${candidate}" ]]; then
    exec "${candidate}" "$@"
  fi
done

cli_candidates=(
  "/Applications/Fluxion.app/Contents/MacOS/fluxion"
  "${HOME}/Applications/Fluxion.app/Contents/MacOS/fluxion"
  "${HOME}/.cargo/bin/fluxion"
  "${HOME}/.local/bin/fluxion"
)
if [[ -n "${repo_root}" ]]; then
  cli_candidates+=(
    "${repo_root}/target/release/fluxion"
    "${repo_root}/target/debug/fluxion"
  )
fi
if [[ -n "${cargo_target}" ]]; then
  cli_candidates+=(
    "${cargo_target}/release/fluxion"
    "${cargo_target}/debug/fluxion"
  )
fi

for candidate in "${cli_candidates[@]}"; do
  if [[ -x "${candidate}" ]]; then
    exec "${candidate}" mcp "$@"
  fi
done

echo "error: could not locate fluxion-mcp or fluxion binary. Install Fluxion.app or run 'cargo build --release -p fluxion-cli --bins'." >&2
exit 127
