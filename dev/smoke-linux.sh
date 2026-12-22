#!/usr/bin/env bash
# Drive the packaged executable in a private X display with an empty profile.
set -euo pipefail
binary="$(realpath "${1:-target/desktop/usr/bin/db-hero}")"
test -x "$binary"
mkdir -p target
shot="$PWD/target/linux-diagram.png"

xvfb-run -a -s '-screen 0 1700x1060x24 -dpi 96 -noreset -nolisten tcp' \
    bash -s -- "$binary" "$shot" <<'X11'
set -euo pipefail
umask 077
workdir="$(mktemp -d /tmp/dbhero-ui.XXXXXXXX)"
readonly workdir
export HOME="$workdir"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/cache" XDG_RUNTIME_DIR="$HOME/runtime"
export XDG_SESSION_TYPE=x11 RUST_LOG=db_hero=info,dbhero_engine=info
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
mkdir -p "$XDG_CONFIG_HOME/dbhero" "$XDG_RUNTIME_DIR" "$XDG_CACHE_HOME"
echo '{"translucent":false,"editor_translucent":false}' >"$XDG_CONFIG_HOME/dbhero/settings.json"
for driver in /usr/share/vulkan/icd.d/lvp_icd*.json; do
    if [[ -f "$driver" ]]; then export VK_DRIVER_FILES="$driver"; break; fi
done
"$1" >"$HOME/app.log" 2>&1 &
app=$!
window=
shot=$2
finish() {
    if [[ $? -ne 0 ]]; then
        tail -n 40 "$HOME/app.log"
        if [[ -n "$window" ]]; then import -window "$window" "$shot" || true; fi
    fi
    kill -TERM "$app" 2>/dev/null || true
    wait "$app" || true
    if [[ $workdir == /tmp/dbhero-ui.???????? && -O $workdir && ! -L $workdir ]]; then
        rm -r -- "$workdir"
    fi
}
trap finish EXIT
wait_for_log() {
    for attempt in {1..80}; do
        kill -0 "$app"
        if grep -Eq "$1" "$HOME/app.log"; then return; fi
        sleep 0.25
    done
    echo "Expected DB Hero event missing: $1" >&2
    return 1
}
wait_for_log 'Окно готово|Window ready'
window="$(timeout 10s xdotool search --sync --onlyvisible --name 'DB Hero' | head -n 1)"
xdotool windowfocus "$window" windowsize "$window" 1576 955 windowmove "$window" 35 40
sleep 1
xdotool mousemove --window "$window" 555 175 click 1 key --clearmodifiers ctrl+t
sleep 0.5
xdotool type --clearmodifiers --delay 45 'select 42;'
xdotool key --clearmodifiers ctrl+Return
wait_for_log 'engine="sqlite-demo" action="console".*count=1$'

# Search unopened columns. The demo has both audit.customer_id and
# orders.customer_id. Enter should open audit's single group of columns.
xdotool mousemove --window "$window" 90 101 click 1
xdotool type --clearmodifiers --delay 35 'customer_i'
wait_for_log 'engine="sqlite-demo" action="catalog_search".*count=2$'
sleep 0.4
xdotool key --clearmodifiers Return
wait_for_log 'engine="sqlite-demo" action="describe".*count=1$'
xdotool mousemove --window "$window" 90 101 click 1 key --clearmodifiers ctrl+a BackSpace
sleep 0.5
echo "Catalog search found both customer_id columns and opened audit"

# Use the palette's language-independent keyword for the ER diagram.
xdotool mousemove --window "$window" 555 175 click 1 key --clearmodifiers ctrl+k
sleep 0.5
xdotool type --clearmodifiers --delay 40 'relations'
xdotool key --clearmodifiers Return
wait_for_log 'engine="sqlite-demo" action="diagram".*count=4$'
sleep 1
xdotool key --clearmodifiers ctrl+f
sleep 0.25
xdotool type --clearmodifiers --delay 40 'customers'
sleep 0.8
import -window "$window" "$shot"
# A process with a working event loop can still render a blank Vulkan surface.
colors="$(identify -format '%k' "$shot")"
test "$colors" -gt 100
kill -0 "$app"
echo "SQLite query and four-table ER diagram ready ($colors colors)"
X11
