#!/usr/bin/env bash
# Self-contained headless Sway session. Never manipulates a user's desktop.
set -euo pipefail
pet=$(realpath "$1")
device=$(realpath "$2")
for bin in sway swaymsg grim python3; do command -v "$bin" >/dev/null; done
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
python3 - "$d/test.png" <<'PY'
import struct,sys,zlib
def chunk(tag,b):
    return struct.pack(">I",len(b))+tag+b+struct.pack(">I",zlib.crc32(tag+b))
data=b"".join(b"\0"+b"".join(bytes((221,42,75,255 if 16<=x<48 and 16<=y<48 else 0)) for x in range(64)) for y in range(64))
open(sys.argv[1],"wb").write(b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",64,64,8,6,0,0,0))+chunk(b"IDAT",zlib.compress(data))+chunk(b"IEND",b""))
PY
"$pet" --sprite "$d/test.png" --x 120 --y 120 --right-click-quits --ipc-endpoint smoke >"$d/pet.log" 2>&1 &
child=$!
for i in {1..100}; do
    grep -q 'ready mode=sprite backend=linux_wayland_layer_shell' "$d/pet.log" && break
    sleep 0.05
done
sleep 0.15
grim -g '120,120 64x64' -t ppm - | python3 -c '
import sys
b=sys.stdin.buffer.read().split(b"\n",3)[3]
assert b[(32*64+32)*3:][:3]==bytes([221,42,75]), "static frame missing"
assert b[:3]!=bytes([221,42,75]), "border not transparent"'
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
