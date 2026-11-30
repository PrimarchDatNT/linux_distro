# Công cụ chạy thử

Chạy thử compositor thật (không chỉ biên dịch) ngay trên Mac Apple Silicon, trong một máy ảo Linux:
compositor chạy lồng trong một sway không màn hình (headless, vẽ bằng CPU), được điều khiển bằng
bàn phím và chuột ảo, rồi chụp màn hình để xem.

```
vm-test/setup.sh   Dựng máy ảo Lima (Ubuntu LTS ARM), cài thư viện, Rust, font, rồi dựng code.
vm-test/t.sh       Chạy trong máy ảo: bật sway + compositor, mở app, gõ phím, kéo chuột, chụp.
vm-test/fake-mpris.py  Trình phát nhạc giả (MPRIS) in ra mọi lệnh nhận được, để thử phím phát nhạc.
remote-build.sh    Dựng gói Arch trên một máy Arch/Manjaro trong mạng (khoảng 2 phút lần đầu, nhanh
                   hơn GitHub CI nhiều), lấy gói về dist/, cài lên máy thử nếu muốn:
                   tools/remote-build.sh MÁY_DỰNG [MÁY_CÀI]
vkbd/              Bàn phím và chuột ảo (zwp_virtual_keyboard_v1, zwlr_virtual_pointer_v1).
```

## Dựng máy ảo (một lần)

```sh
brew install lima
tools/vm-test/setup.sh          # tạo máy ảo tên "ld"
```

Thư mục nhà của Mac được gắn vào máy ảo ở chế độ chỉ đọc, cùng đường dẫn. Code được dựng ra
`~/target` bên trong máy ảo. Sửa code trên Mac xong thì dựng lại:
`limactl shell ld -- ~/Desktop/linux_distro/tools/vm-test/t.sh build`.

## Chạy thử

```sh
T=~/Desktop/linux_distro/tools/vm-test/t.sh
limactl shell ld -- $T start              # màn hình ảo 1600×1000, tỉ lệ 1 (start 1.5: HiDPI)
limactl shell ld -- $T app foot           # mở foot bên trong compositor
limactl shell ld -- $T key alt+3          # phím chính là Alt khi chạy lồng
limactl shell ld -- $T drag 700 270 900 400   # kéo chuột trái
limactl shell ld -- $T keydown XF86AudioRaiseVolume   # giữ phím (keyup để thả)
limactl shell ld -- python3 ~/Desktop/linux_distro/tools/vm-test/fake-mpris.py Thu Playing   # trình phát nhạc giả (MPRIS)
limactl shell ld -- $T shot thu           # chụp → ~/ld-test/thu.png trong máy ảo
limactl copy ld:/home/$USER.guest/ld-test/thu.png /tmp/thu.png
limactl shell ld -- $T log                # nhật ký của compositor
```

**Tự tay thử trên Mac.** Bật màn hình cho máy ảo (một lần):
`limactl stop ld && limactl edit ld --set '.video.display = "vz"' && limactl start ld`. Trên Mac hiện
cửa sổ "Lima: ld" là màn hình của máy ảo. Chạy `limactl shell ld -- $T desktop`: compositor chạy
thật trên màn hình đó (DRM/KMS, libinput, logind; như phiên đăng nhập trên máy thật), bấm vào cửa sổ
để dùng chuột và bàn phím, phím chính là Option (Alt). Sửa code xong thì `$T build` rồi `$T desktop`
để chạy bản mới; `$T desktop stop` trả lại màn hình đăng nhập. Máy ảo không có Wi-Fi, Bluetooth,
loa, pin: thêm `LINUX_DISTRO_FAKE_SYSTEM=1` trước `$T start` hay `$T desktop` để trung tâm điều khiển
dùng dữ liệu giả (bấm thử mọi nút, không đụng gì tới máy). `limactl screenshot ld -o anh.png`
chụp màn hình máy ảo.

Màn khoá kiểm tra mật khẩu thật qua PAM: đặt một mật khẩu thử cho người dùng trong máy ảo
(`echo "$USER:matkhauthu" | sudo chpasswd`), rồi `key alt+l`, `type matkhauthu`, `key Return`.

## Giới hạn

- Máy ảo không có GPU thật (vẽ bằng CPU). Với `desktop`, đường chạy trên phần cứng (DRM/KMS,
  libinput, logind) được thử trên card màn hình ảo; card thật (NVIDIA, AMD, Intel), nhiều màn
  hình, chuyển TTY vẫn phải thử trên máy thật.
- Máy ảo là ARM (aarch64), gói pacman là x86_64: hai bản dựng riêng, cùng mã nguồn.
- wtype không dùng được (nó tự tạo bảng phím riêng nên compositor lồng hiểu sai phím); lệnh con
  trỏ của sway cũng không (sway không màn hình không có thiết bị chuột). Vì thế mới có `vkbd`.
