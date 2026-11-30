#!/bin/bash
# Chạy thử compositor lồng trong sway không màn hình (headless), trong máy ảo Linux (xem
# tools/README.md). Mọi lệnh chạy bên trong máy ảo, ví dụ từ Mac:
#   limactl shell ld -- ~/Desktop/linux_distro/tools/vm-test/t.sh start
#
#   t.sh build                                  dựng compositor, bar, lock và vkbd
#   t.sh start [tỉ lệ] [tham số compositor…]   bật sway + compositor (phím chính là Alt)
#   t.sh app <lệnh…>                            mở app bên trong compositor
#   t.sh key alt+3 alt+shift+Left …             tổ hợp phím (bàn phím ảo, mã phím thật)
#   t.sh type chữ                               gõ chữ
#   t.sh move X Y | down [right|middle] | up [right|middle]
#                                               chuột ảo (toạ độ màn hình 1600×1000)
#   t.sh scroll N                               cuộn N nấc tại con trỏ (dương: xuống, âm: lên)
#   t.sh keydown PHÍM | keyup PHÍM              nhấn giữ / thả một phím (vd. XF86AudioRaiseVolume)
#   t.sh drag X1 Y1 X2 Y2 [bước] [hold]         kéo chuột trái (hold: chưa thả)
#   t.sh dblclick X Y                           bấm đúp
#   t.sh shot [tên]                             chụp màn hình → ~/ld-test/<tên>.png
#   t.sh log [số dòng] | state | alive | stop
#   t.sh desktop [stop]                         chạy thật trên màn hình của máy ảo (tty1, cần
#                                               video.display của Lima), stop: trả lại màn hình
#                                               đăng nhập
set -u
REPO=$(cd "$(dirname "$0")/../.." && pwd)
D=$HOME/ld-test
mkdir -p "$D"
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
# Mã nguồn trên Mac được gắn vào máy ảo ở chế độ chỉ đọc: dựng ra thư mục trong máy ảo.
TARGET=${CARGO_TARGET_DIR:-$HOME/target}
BIN=$TARGET/debug
VKBD=$TARGET/vkbd/release/vkbd

host_env() {
    export WAYLAND_DISPLAY=$(cat "$D/host_display")
    export SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock 2>/dev/null | head -1)
}

inner_display() {
    grep -o 'WAYLAND_DISPLAY=[^ ]*' "$D/comp.log" 2>/dev/null | head -1 | cut -d= -f2
}

cmd=${1:-}
shift || true
case "$cmd" in
build)
    [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
    (cd "$REPO" && CARGO_TARGET_DIR=$TARGET cargo build --locked -p compositor -p bar -p lock) || exit 1
    (cd "$REPO/tools/vkbd" && CARGO_TARGET_DIR=$TARGET/vkbd cargo build --locked --release) || exit 1
    ;;
start)
    scale=${1:-1}
    shift || true
    [ -f "$HOME/us.xkb" ] || xkbcli compile-keymap --layout us > "$HOME/us.xkb"
    pkill -f "$BIN/compositor" 2>/dev/null
    pkill -f "vkbd daemon" 2>/dev/null
    pkill -x sway 2>/dev/null
    pkill -x foot 2>/dev/null
    sleep 0.5
    rm -f "$XDG_RUNTIME_DIR"/wayland-* "$XDG_RUNTIME_DIR"/sway-ipc.*.sock
    cat > "$D/sway.conf" <<EOF
output HEADLESS-1 resolution 1600x1000 scale $scale
default_border none
focus_follows_mouse no
EOF
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 \
        setsid nohup sway -c "$D/sway.conf" > "$D/sway.log" 2>&1 < /dev/null &
    for _ in $(seq 50); do
        s=$(ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' | head -1)
        [ -n "$s" ] && break
        sleep 0.1
    done
    echo "$s" > "$D/host_display"
    host_env
    rm -f "$D/vin"
    mkfifo "$D/vin"
    setsid nohup "$VKBD" daemon "$D/vin" > "$D/vin.log" 2>&1 < /dev/null &
    sleep 0.5
    LIBGL_ALWAYS_SOFTWARE=1 RUST_BACKTRACE=1 RUST_LOG=warn \
        setsid nohup "$BIN/compositor" --backend winit --mod alt "$@" > "$D/comp.log" 2>&1 < /dev/null &
    for _ in $(seq 50); do
        [ -n "$(inner_display)" ] && break
        sleep 0.1
    done
    sleep 1.5
    echo "sway: $s, compositor: $(inner_display)"
    ;;
app)
    WAYLAND_DISPLAY=$(inner_display) setsid nohup "$@" > "$D/app-$(basename "$1").log" 2>&1 < /dev/null &
    sleep 1.5
    ;;
key)
    echo "key $*" > "$D/vin"
    sleep 0.4
    ;;
type)
    host_env
    "$VKBD" "type:$*"
    sleep 0.3
    ;;
dblclick)
    echo "move $1 $2" > "$D/vin"
    sleep 0.1
    printf 'down\nup\ndown\nup\n' > "$D/vin"
    sleep 0.5
    ;;
move | down | up | scroll | keydown | keyup)
    echo "$cmd $*" > "$D/vin"
    sleep 0.15
    ;;
drag)
    x1=$1 y1=$2 x2=$3 y2=$4 n=${5:-8}
    echo "move $x1 $y1" > "$D/vin"
    sleep 0.1
    echo "down" > "$D/vin"
    sleep 0.1
    for i in $(seq 1 "$n"); do
        echo "move $((x1 + (x2 - x1) * i / n)) $((y1 + (y2 - y1) * i / n))" > "$D/vin"
        sleep 0.05
    done
    sleep 0.2
    [ "${6:-}" = "hold" ] || { echo "up" > "$D/vin"; sleep 0.3; }
    ;;
shot)
    host_env
    sleep 0.4
    grim "$D/${1:-shot}.png" && echo "$D/${1:-shot}.png"
    ;;
log)
    tail -n "${1:-40}" "$D/comp.log"
    ;;
state)
    # Trạng thái compositor gửi cho thanh bar (danh sách cửa sổ, desktop đang xem).
    sock=$(ls "$XDG_RUNTIME_DIR"/linux-distro-*.sock 2>/dev/null | head -1)
    timeout 1 socat - "UNIX-CONNECT:$sock" 2>/dev/null | head -1
    ;;
alive)
    pgrep -f "$BIN/compositor" > /dev/null && echo "compositor đang chạy" || echo "compositor ĐÃ DỪNG"
    ;;
stop)
    pkill -f "$BIN/compositor"
    pkill -f "vkbd daemon"
    pkill -x sway
    ;;
desktop)
    # Phiên thật trên tty1 của máy ảo: đăng nhập qua PAM như người dùng, compositor điều khiển màn
    # hình (DRM/KMS) và bàn phím, chuột (libinput) qua logind. Xem trong cửa sổ "Lima: …" trên Mac.
    if [ "${1:-}" = "stop" ]; then
        sudo systemctl stop ld-desktop
        sudo systemctl start getty@tty1
        exit 0
    fi
    sudo tee /etc/systemd/system/ld-desktop.service > /dev/null <<EOF
[Unit]
Description=linux-distro trên màn hình của máy ảo (tty1)
After=systemd-user-sessions.service
Conflicts=getty@tty1.service

[Service]
User=$(id -un)
PAMName=login
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes
UtmpIdentifier=tty1
UtmpMode=user
StandardInput=tty
StandardOutput=journal
StandardError=journal
WorkingDirectory=$HOME
Environment=XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=linux-distro RUST_LOG=warn RUST_BACKTRACE=1
Environment=LINUX_DISTRO_FAKE_SYSTEM=${LINUX_DISTRO_FAKE_SYSTEM:-}
ExecStart=$BIN/compositor --backend udev --mod alt
EOF
    sudo systemctl daemon-reload
    sudo systemctl stop ld-session 2>/dev/null
    sudo systemctl restart ld-desktop
    sleep 3
    systemctl is-active ld-desktop && journalctl -u ld-desktop --no-pager -o cat -n 6 | grep -v '^$'
    ;;
*)
    sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
    ;;
esac
