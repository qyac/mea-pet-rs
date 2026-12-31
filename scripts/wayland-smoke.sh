#!/usr/bin/env bash
# Self-contained headless Sway session. Never manipulates a user's desktop.
set -euo pipefail
pet=$(realpath "$1")
device=$(realpath "$2")
for bin in sway swaymsg grim base64 od head tail tr; do command -v "$bin" >/dev/null; done
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK WAYLAND_SOCKET
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
d=$XDG_RUNTIME_DIR
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 XDG_SESSION_TYPE=wayland
printf 'xwayland disable\noutput HEADLESS-1 resolution 1280x800\n' > "$d/config"
sway -c "$d/config" >"$d/sway.log" 2>&1 &
compositor=$!
child=
cleanup() {
    if [ -n "$child" ]; then kill "$child" 2>/dev/null || true; wait "$child" 2>/dev/null || true; fi
    kill "$compositor" 2>/dev/null || true
    wait "$compositor" 2>/dev/null || true
    if [ -f "$d/pet.log" ]; then cat "$d/pet.log"; fi
    rm -rf -- "$d"
}
trap cleanup EXIT
for i in {1..60}; do
    sockets=("$d"/wayland-*)
    [ -S "${sockets[0]}" ] && break
    sleep 0.05
done
export WAYLAND_DISPLAY="${sockets[0]##*/}"
ipc=("$d"/sway-ipc.*.sock)
export SWAYSOCK="${ipc[0]}"
[ -S "$SWAYSOCK" ] || { cat "$d/sway.log"; exit 1; }
touch "$d/meapet-private-test"
# Fixed 64 x 64 transparent PNG with a 32 x 32 opaque RGB(221,42,75) square.
base64 -d > "$d/test.png" <<'PNG'
iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAAXNSR0IArs4c6QAAAARnQU1BAACx
jwv8YQUAAAAJcEhZcwAADsMAAA7DAcdvqGQAAADCSURBVHhe7c6hDcNQAMXAP09X6f4ws7T8SBTi
kHeSuc+ZmZmZmZmZmXno+nx/b+ZPzqE6f3IO1fmTc6jOn5xDdf7kHKrzJ+dQnT85h+r8yTlU50/O
oTp/cg7V+ZNzqM6fnEN1/uQcqvMn51CdPzmH6vzJOVTnT86hOn9yDtX5k3Oozp+cQ3X+5Byq8yfn
UJ0/OYfq/Mk5VOdPzqE6f3IO1fmTc6jOn5xDdf7kHKrzJ+dQnT85h+r8mZmZmZmZmZm58wckF0SI
ts8kBgAAAABJRU5ErkJggg==
PNG
"$pet" --sprite "$d/test.png" --x 120 --y 120 --right-click-quits --ipc-endpoint smoke >"$d/pet.log" 2>&1 &
child=$!
for i in {1..100}; do
    grep -q 'ready mode=sprite backend=linux_wayland_layer_shell' "$d/pet.log" && break
    sleep 0.05
done
sleep 0.15
grim -g '120,120 64x64' -t ppm - > "$d/frame.ppm"
# P6 stores the raster as the last width * height * 3 bytes.
[ "$(head -n 1 "$d/frame.ppm")" = P6 ]
tail -c $((64*64*3)) "$d/frame.ppm" > "$d/rgb"
pixel() { od -An -tx1 -j "$1" -N 3 "$d/rgb" | tr -d '[:space:]'; }
[ "$(pixel $(((32*64+32)*3)))" = dd2a4b ] || { echo 'static frame missing' >&2; exit 1; }
[ "$(pixel 0)" != dd2a4b ] || { echo 'border not transparent' >&2; exit 1; }
timeout 6 "$device"
grep -q 'drag_end origin=(180, 170)' "$d/pet.log"
grep -q 'right_click' "$d/pet.log"
for i in {1..60}; do
    kill -0 "$child" 2>/dev/null || break
    sleep 0.05
done
if kill -0 "$child" 2>/dev/null; then echo "right-click did not exit" >&2; exit 1; fi
wait "$child"
child=
echo "PASS: static alpha, transparent click, drag and opaque right-click"
