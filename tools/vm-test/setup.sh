#!/bin/sh
# Dựng máy ảo Linux (Lima, Ubuntu LTS ARM) trên Mac Apple Silicon để chạy thử compositor.
# Chạy trên Mac:  tools/vm-test/setup.sh [tên máy ảo, mặc định ld]
# Cần: brew install lima. Máy ảo chiếm chừng 6 GB RAM khi chạy, ổ đĩa tối đa 40 GB.
set -eu
NAME=${1:-ld}
REPO=$(cd "$(dirname "$0")/../.." && pwd)

if ! limactl list -q 2>/dev/null | grep -qx "$NAME"; then
    # Ảnh Ubuntu tải thẳng từ cloud-images.ubuntu.com (ảnh Fedora có thể bị mirror chặn, ảnh Arch
    # cho ARM của Lima đã cũ).
    limactl create --name="$NAME" --cpus=6 --memory=6 --disk=40 --vm-type=vz --mount-type=virtiofs \
        --tty=false template:ubuntu-lts
fi
limactl start "$NAME"

limactl shell "$NAME" -- bash -lc "
set -e
sudo DEBIAN_FRONTEND=noninteractive apt-get update -qq
# Thư viện để dựng; sway (làm màn hình ảo), foot, grim (chụp màn hình), xkbcli (bảng phím).
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq build-essential pkg-config curl git \
    libwayland-dev libxkbcommon-dev libinput-dev libudev-dev libgbm-dev libegl-dev libgles-dev \
    libdrm-dev libseat-dev libpam0g-dev libsystemd-dev \
    sway foot grim socat mesa-utils libgl1-mesa-dri fonts-dejavu-core libxkbcommon-tools
command -v cargo >/dev/null || [ -f ~/.cargo/env ] || \
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
# Font của distro, lấy từ Mac (thư mục nhà của Mac được gắn vào máy ảo, chỉ đọc).
mkdir -p ~/.local/share/fonts
cp '$HOME'/Library/Fonts/RobotoMonoNerdFontPropo-*.ttf ~/.local/share/fonts/ 2>/dev/null || \
    echo 'Mac chưa có RobotoMono Nerd Font Propo: chữ sẽ dùng font dự phòng.'
xkbcli compile-keymap --layout us > ~/us.xkb
"
limactl shell "$NAME" -- "$REPO/tools/vm-test/t.sh" build
echo "Xong. Thử: limactl shell $NAME -- $REPO/tools/vm-test/t.sh start"
