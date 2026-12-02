#!/usr/bin/env bash
# Dựng gói Arch trên một máy Arch/Manjaro trong mạng (nhanh hơn GitHub CI nhiều), lấy gói về dist/,
# và nếu có MÁY_CÀI thì cài luôn lên máy đó.
#
#   tools/remote-build.sh MÁY_DỰNG [MÁY_CÀI]      # tên máy theo ~/.ssh/config
#
# MÁY_DỰNG cần: rust (cargo), base-devel, và các thư viện dựng (libinput, mesa, seatd, libxkbcommon,
# wayland, pam). Không cần sudo. Mã nguồn được rsync vào ~/linux_distro của máy đó; kết quả dịch giữ
# lại ở packaging/arch/src nên từ lần thứ hai chỉ dịch phần code đổi.
# MÁY_CÀI cần sudo không mật khẩu cho pacman.
set -euo pipefail

build=${1:?cần tên máy dựng (theo ~/.ssh/config)}
install=${2:-}
repo=$(cd "$(dirname "$0")/.." && pwd)
dir=linux_distro
ssh_opts=(-o BatchMode=yes -o ConnectTimeout=10)

rsync -az --delete \
    --exclude target/ --exclude dist/ --exclude .git/ \
    --exclude 'packaging/arch/src/' --exclude 'packaging/arch/pkg/' --exclude '*.pkg.tar.zst' --exclude .DS_Store \
    --exclude 'packaging/arch/GoogleSans*' --exclude 'packaging/arch/lucide-static*' \
    -e "ssh ${ssh_opts[*]}" "$repo/" "$build:$dir/"

start=$(date +%s)
ssh "${ssh_opts[@]}" "$build" "cd $dir/packaging/arch && rm -f ./*.pkg.tar.zst \
    && { makepkg -f --nodeps --noconfirm > ~/linux-distro-build.log 2>&1 || { tail -40 ~/linux-distro-build.log; exit 1; }; }"
echo "Dựng xong trên $build sau $(( $(date +%s) - start )) giây."

pkg=$(ssh "${ssh_opts[@]}" "$build" "ls $dir/packaging/arch/linux-distro-desktop-[0-9]*.pkg.tar.zst" | head -1)
mkdir -p "$repo/dist"
scp -q "${ssh_opts[@]}" "$build:$pkg" "$repo/dist/"
name=$(basename "$pkg")
echo "Gói: dist/$name"

if [ -n "$install" ]; then
    scp -q "${ssh_opts[@]}" "$repo/dist/$name" "$install:/tmp/"
    ssh "${ssh_opts[@]}" "$install" "sudo pacman -U --noconfirm /tmp/$name > /dev/null && rm -f /tmp/$name && pacman -Q linux-distro-desktop"
fi
