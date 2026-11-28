#!/usr/bin/env bash
# Local launcher for Cateye components (Linux / macOS).
#
#   ./scripts_local/cateye.sh hub                 # run the chat hub (foreground)
#   ./scripts_local/cateye.sh agent               # run the Cateye agent
#   ./scripts_local/cateye.sh simulate [speed] [scenario.toml]
#   ./scripts_local/cateye.sh tui                 # open the viewer
#   ./scripts_local/cateye.sh demo [speed]        # hub + agent + simulator in background, TUI in foreground
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$ROOT/app"
LOGS="$ROOT/scripts_local/logs"
EXE="$APP/target/release/cateye"
CMD="${1:-}"
SPEED="${2:-1.0}"
SCENARIO="${3:-}"

usage() { sed -n '2,8p' "$0"; exit 1; }
[[ -z "$CMD" ]] && usage

if [[ ! -f "$APP/.env" ]]; then
  echo "app/.env not found. Copy app/.env.example to app/.env and set CATEYE_HUB_TOKEN." >&2
  exit 1
fi

build() { (cd "$APP" && cargo build --release); }
run() { (cd "$APP" && "$EXE" "$@"); }  # .env is loaded from the working directory

simulate_args() {
  local a=(simulate --speed "$SPEED")
  [[ -n "$SCENARIO" ]] && a+=(--scenario "$(realpath "$SCENARIO")")
  echo "${a[@]}"
}

[[ -x "$EXE" && "$CMD" != "build" ]] || build

case "$CMD" in
  build) ;;
  hub) run hub ;;
  agent) run agent ;;
  simulate) # shellcheck disable=SC2046
    run $(simulate_args) ;;
  tui) run tui ;;
  demo)
    mkdir -p "$LOGS"
    pids=()
    cleanup() { kill "${pids[@]}" 2>/dev/null || true; echo "demo stopped. logs: $LOGS"; }
    trap cleanup EXIT
    (cd "$APP" && exec "$EXE" hub) >"$LOGS/hub.out" 2>"$LOGS/hub.log" & pids+=($!)
    sleep 1
    (cd "$APP" && exec "$EXE" agent) >"$LOGS/agent.out" 2>"$LOGS/agent.log" & pids+=($!)
    sleep 1
    # shellcheck disable=SC2046
    (cd "$APP" && exec "$EXE" $(simulate_args)) >"$LOGS/simulate.out" 2>"$LOGS/simulate.log" & pids+=($!)
    run tui
    ;;
  *) usage ;;
esac
