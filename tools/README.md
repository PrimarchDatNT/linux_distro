# Công cụ chạy thử

Chạy thử compositor thật (không chỉ biên dịch) ngay trên Mac Apple Silicon, trong một máy ảo Linux:
compositor chạy lồng trong một sway không màn hình (headless, vẽ bằng CPU), được điều khiển bằng
bàn phím và chuột ảo, rồi chụp màn hình để xem.

```
vm-test/setup.sh   Dựng máy ảo Lima (Ubuntu LTS ARM), cài thư viện, Rust, font, rồi dựng code.
vm-test/t.sh       Chạy trong máy ảo: bật sway + compositor, mở app, gõ phím, kéo chuột, chụp.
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
limactl shell ld -- $T shot thu           # chụp → ~/ld-test/thu.png trong máy ảo
limactl copy ld:/home/$USER.guest/ld-test/thu.png /tmp/thu.png
limactl shell ld -- $T log                # nhật ký của compositor
```

Màn khoá kiểm tra mật khẩu thật qua PAM: đặt một mật khẩu thử cho người dùng trong máy ảo
(`echo "$USER:matkhauthu" | sudo chpasswd`), rồi `key alt+l`, `type matkhauthu`, `key Return`.

## Giới hạn

- Máy ảo không có GPU hay màn hình thật: chỉ thử được backend chạy lồng (winit). Phần chạy thẳng
  trên phần cứng (DRM/KMS, libinput, chuyển TTY, NVIDIA) vẫn phải thử trên máy thật.
- Máy ảo là ARM (aarch64), gói pacman là x86_64: hai bản dựng riêng, cùng mã nguồn.
- wtype không dùng được (nó tự tạo bảng phím riêng nên compositor lồng hiểu sai phím); lệnh con
  trỏ của sway cũng không (sway không màn hình không có thiết bị chuột). Vì thế mới có `vkbd`.
