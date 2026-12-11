# TRE

Distro nhẹ dựa trên CachyOS, phần riêng là giao diện: một thanh bar và ba desktop. Tên đọc là "tre"
như cây tre; "tre" cũng là "ba" trong tiếng Ý, Thuỵ Điển (ba desktop), và chữ R là Rust, ngôn ngữ viết
toàn bộ desktop.

- **Desktop 1**: mọi cửa sổ toàn màn hình, chuyển qua lại bằng tab trên thanh bar.
- **Desktop 2**: một vùng cố định tự chia ô cho cửa sổ mới, kéo khe giữa hai ô để chỉnh tỉ lệ.
- **Desktop 3**: cửa sổ tự do, kéo thả chồng lên nhau như KDE.

Giao diện dùng bảng màu "Materia Manjaro" (giống Ghostty). Chữ dùng font chung đã chọn trong KDE
(System Settings → Text & Fonts, ví dụ Noto Sans Medium), giống mọi app KDE; chưa chọn thì dùng Google
Sans (giấy phép OFL, gói của distro cài kèm). Biểu tượng lấy từ bộ [Lucide](https://lucide.dev)
(font `lucide.ttf`, giấy phép ISC, gói của distro cài kèm). Chữ trên giao diện bằng tiếng Anh (README
và chú thích trong code vẫn tiếng Việt).

## Cấu trúc

```
crates/
  layout/      Thư viện thuần Rust: Desktop 1 (Tabs), cây chia ô Desktop 2 (TileTree), cửa sổ tự do
               Desktop 3 (Floating), Alt+Tab (Switcher). Không phụ thuộc giao diện hay compositor, có test.
  textrender/  Bộ render chữ: ghép chữ HarfRust → dựng nét + hinting Skrifa → tô điểm ảnh zeno (xám
               hoặc điểm con RGB) → trộn màu sRGB, tuyến tính hoặc kiểu DirectWrite. Mặc định giống
               hệt terminal của Zed (có test so từng điểm ảnh với ảnh chụp Zed).
  platform/    Phần dùng chung không dính giao diện: thư mục XDG, đọc file `.desktop` / `kdeglobals`,
               tìm chương trình trong PATH, giờ và ngày, giữ mật khẩu và xoá trắng khi bỏ.
  ui-kit/      Bộ phận giao diện dùng chung: bảng màu (một tên cho mỗi màu), `Painter` vẽ chữ và hình
               theo pixel logic, nạp font, biểu tượng, bo góc, vùng bấm, ghi PNG; tính năng `wayland`
               thêm phần smithay-client-toolkit chung cho thanh bar và màn khoá.
  ipc/         Giao thức compositor ↔ bar: mỗi dòng một tin JSON qua Unix socket; tìm socket của phiên.
  compositor/  Compositor Wayland tự viết trên Smithay 0.7 (`tre`). Chỉ chạy trên Linux.
    domain/      luật thuần và dữ liệu: cấu hình, app tự khởi động, terminal, số liệu khung hình,
                 ảnh chụp, thiết lập chữ của KDE (mọi hệ điều hành, có test)
    ui/          vẽ thanh tiêu đề bằng CPU
    ports.rs     giao diện với bên ngoài: `ProcessLauncher` (mở chương trình con), có bản giả cho test
    state/       `Comp` (trạng thái compositor): ba desktop, xếp cửa sổ, hình học màn hình, khoá màn
                 hình, mở app, trang trí cửa sổ, tỉ lệ màn hình
    render/      cảnh vẽ lên màn hình, con trỏ, ảnh thanh tiêu đề; trait `Backend` (nơi vẽ ra)
    input/       phím tắt (`keys`), việc của phím tắt (`actions`), chuột, kéo thả, phím âm lượng
    wayland/     các giao thức Wayland: mỗi file một nhóm `*Handler` của Smithay và `delegate_*!`
    backend/     `udev/` (phần cứng: DRM/KMS, libinput, libseat; tách dò màn hình, nhịp vẽ, chụp ảnh)
                 và `winit` (chạy lồng), đều cài trait `Backend`
    services/    chương trình con (`Children`), IPC cho thanh bar, D-Bus chụp màn hình cho Spectacle
    app/         dựng tất cả lại: tham số dòng lệnh, chương trình của phiên, `--stats`
  bar/         Thanh bar (`tre-bar`): client layer-shell, tự vẽ bằng CPU.
    model/       dữ liệu và luật thuần: trạng thái máy, khay, trình phát nhạc, app, lịch, thiết bị
    ui/          vẽ và vùng bấm: thanh bar, trung tâm điều khiển, menu ứng dụng, bảng mức
    services/    luồng chạy nền: trạng thái máy (trait `SystemBackend`: máy thật / chế độ thử), khay
                 và trình phát nhạc (D-Bus), thiết bị cắm vào (udev), file .desktop, biểu tượng
    link.rs      nói chuyện với compositor (trait `CompositorLink`, bản thật qua socket IPC)
    app/         `Bar`: nối tất cả trên Wayland; xử lý bấm, phím; `wayland.rs` là phần sctk
  lock/        Màn hình khoá (`tre-lock`): client ext-session-lock, kiểm tra mật khẩu qua PAM,
               tự vẽ bằng ui-kit. Không dùng `ipc`: chạy được trên mọi compositor có ext-session-lock.
  greeter/     Màn hình đăng nhập (`tre-greeter`) cho greetd: client layer-shell trong `tre --greeter`,
               đăng nhập qua giao thức IPC của greetd, tự vẽ bằng ui-kit giống màn khoá.
  perf/        Theo dõi hiệu năng khung hình (`tre-perf`): cửa sổ xdg-shell tự vẽ bằng ui-kit, hỏi
               compositor qua IPC (lệnh `trace`). `model` (dữ liệu, gộp theo cột, có test), `draw`
               (vẽ, mọi hệ điều hành, `--preview` ra PNG), `poll` (luồng hỏi), `app/` (phần sctk).
  font-lab/    Công cụ xuất ảnh so sánh các kiểu render với tiếng Việt.
```

Chiều phụ thuộc giữa các tầng (tầng trên chỉ dùng tầng dưới, không ngược lại):

- `domain` / `model`: không dùng Smithay, D-Bus hay Wayland; chạy và test được trên mọi hệ điều hành.
- `ui`: chỉ vẽ (ui-kit, textrender) từ dữ liệu được đưa vào, trả về ảnh và vùng bấm.
- `services`: luồng riêng nói chuyện với bên ngoài (D-Bus, udev, công cụ dòng lệnh, file); gửi kết
  quả về vòng sự kiện qua kênh. Không gọi lên `ui` hay `app`.
- Compositor: `state` giữ `Comp`; `render` không biết `Comp` (nhận `Scene`); `wayland/` là nơi duy
  nhất cài handler của Smithay; `backend/` cài trait `Backend` để `Comp` không biết đang chạy trên
  phần cứng hay lồng.
- Trait chỉ đặt ở ranh giới thật, nơi có hai bản (thật / giả để test, hay hai backend):
  `Backend`, `ProcessLauncher` (compositor), `CompositorLink`, `SystemBackend` (thanh bar).

## Cài lên CachyOS / Arch để thử

Cài xong, màn hình đăng nhập có thêm phiên **TRE**. Hệ thống đang có giữ nguyên, muốn quay
lại thì đăng xuất và chọn phiên cũ.

**Cách 1: gói dựng sẵn.** Mỗi lần đẩy lên `main`, GitHub Actions dựng gói x86_64 trên một máy Arch
sạch. Vào tab Actions của repo, mở lần chạy mới nhất, tải `tre-desktop-x86_64` ở mục
Artifacts (hoặc `gh run download -n tre-desktop-x86_64`), giải nén rồi:

```sh
sudo pacman -U tre-desktop-*.pkg.tar.zst
```

**Cách 2: tự dựng trên máy.**

```sh
git clone https://github.com/PrimarchDatNT/tre-de.git
cd tre-de/packaging/arch
makepkg -si
```

**Máy đang cài bản cũ tên `linux-distro-desktop` (trước 0.21.0):** gói mới thay gói cũ (pacman hỏi gỡ
gói cũ, chọn `y`). Lần đầu vào phiên TRE, `~/.config/linux-distro` và `~/.local/state/linux-distro`
(autostart, cấu hình, lịch sử clipboard, Night Light) tự chuyển sang `~/.config/tre`,
`~/.local/state/tre`. Biến môi trường `LINUX_DISTRO_*` đổi thành `TRE_*`.

Nên cài thêm: `mako` (hiện thông báo; thiếu nó app như Slack treo 25 giây mỗi lần thông báo), `foot` (terminal), `xorg-xwayland` (app X11; gói kèm sẵn xwayland-satellite có vá), `fcitx5 fcitx5-unikey` hoặc
`fcitx5-bamboo` (gõ tiếng Việt), `adwaita-cursors` (con trỏ).

**Thử an toàn trước:** đang ở desktop hiện tại (KDE…), mở terminal và chạy `tre`. Compositor
chạy lồng trong một cửa sổ (phím chính là Alt), không đụng gì tới hệ thống. Ổn rồi mới đăng xuất
và chọn phiên TRE. Cũng có thể thử phiên thật từ TTY: `Ctrl+Alt+F3`, đăng nhập, gõ
`tre-session`.

**Thử khoá màn hình an toàn:** chạy `tre-lock --check` trong terminal, gõ mật khẩu. Ra
"Correct password" thì màn khoá chắc chắn mở được. Sau đó thử khoá trong bản chạy lồng (`Alt+L`): có
kẹt thì chỉ cần đóng cửa sổ đó.

**Màn hình đăng nhập TRE (tuỳ chọn).** Thay Plasma Login, SDDM… bằng màn hình đăng nhập của TRE,
chạy trên greetd: hiện sau vài giây kể cả trên ổ cứng quay (Plasma Login mất khoảng 30 giây vì phải
nạp KWin, Plasma, PipeWire), giao diện giống màn khoá.

```sh
sudo pacman -S greetd
sudo tre-greeter-setup            # bật; khởi động lại máy để dùng
sudo tre-greeter-setup --undo     # trả lại màn hình đăng nhập cũ
tre-greeter-setup --status
```

`tre-greeter-setup` ghi `/etc/greetd/config.toml` và `/etc/pam.d/greetd` (bản cũ giữ ở
`*.tre-backup`; PAM thêm mở ví KWallet / GNOME Keyring bằng mật khẩu đăng nhập như Plasma Login), tạo
`/var/lib/tre-greeter` (nhớ người dùng và phiên lần trước, bộ đệm font và shader, `greeter.log`), nhớ
màn hình đăng nhập đang dùng ở `/etc/greetd/tre-previous-display-manager` (chỉ root ghi được), tắt nó,
bật greetd. `--undo` trả lại đúng cái đó; trước đó đã dùng greetd (tuigreet…) thì giữ greetd với cấu
hình cũ; không biết cái cũ thì cũng giữ greetd, để máy không bị bỏ lại không có màn hình đăng nhập. greetd chạy `/usr/lib/tre/greeter-session` bằng tài khoản
`greeter`: script mở `tre --greeter /usr/bin/tre-greeter` (compositor không thanh bar, không app tự
khởi động, phím tắt không chạy trừ đổi TTY và phím âm lượng / độ sáng; màn hình đăng nhập thoát thì
compositor thoát theo). Màn hình đăng nhập cho chọn người dùng (`↑`/`↓` hoặc hai mũi tên cạnh tên,
khi máy có nhiều tài khoản), phiên (`F3` hoặc nút góc dưới bên trái: mọi phiên Wayland trong
`wayland-sessions`, TRE đứng đầu), tắt máy và khởi động lại (góc dưới bên phải, bấm hai lần). Phiên
mở qua shell đăng nhập của người dùng (`/usr/lib/tre/login-shell` đọc `/etc/profile`, `~/.profile`,
`~/.zprofile`…; với fish lấy thêm biến môi trường `config.fish` đặt) như Plasma Login, SDDM. Compositor hay màn hình đăng nhập không chạy được thì script
chuyển sang `agreety` (màn đăng nhập chữ của greetd), để lúc nào cũng đăng nhập được; xem lỗi ở
`/var/lib/tre-greeter/greeter.log`. Tài khoản không có mật khẩu hay đăng nhập bằng vân tay: bấm Enter
hai lần khi ô mật khẩu trống (lần đầu chỉ hỏi lại, vì với tài khoản có mật khẩu một lần gửi rỗng cũng bị
tính là sai); lời PAM nói trong lúc chờ ("Place your finger…") hiện dưới ô mật khẩu. Người dùng lấy từ
`/etc/passwd` (chưa có ô gõ tên cho tài khoản LDAP, systemd-homed). Gỡ gói `tre-desktop` khi màn hình
đăng nhập TRE đang bật thì gói tự chạy `tre-greeter-setup --undo` trước. Xem trước không cần greetd:
`tre-greeter --preview dn.png [--state idle|typing|checking|finger|empty|wrong|problem|confirm]`,
`tre-greeter --list` (người dùng, phiên sẽ hiện).

**Máy có ananicy-cpp (CachyOS):** gói cài thêm `/etc/ananicy.d/tre.rules`. Màn hình đăng
nhập bị ananicy xếp loại "Launcher" (nice 16) và compositor do nó mở thừa kế nice 16: máy hơi bận là
compositor lỡ nhịp vẽ. Luật đưa compositor, xwayland-satellite, màn khoá, fcitx5 về loại LowLatency_RT
(nice -12, như kwin_wayland, sway, niri); compositor tự đặt nice 0 cho app nó mở. Cài xong chạy
`sudo systemctl restart ananicy-cpp` để nạp luật.

**Card NVIDIA (driver độc quyền):** cần bật kernel mode setting, `nvidia-drm.modeset=1` (CachyOS
thường bật sẵn; kiểm tra bằng `cat /sys/module/nvidia_drm/parameters/modeset`, phải ra `Y`).

**Khi đang trong phiên:**

| Phím | Việc |
|---|---|
| `Super` (bấm rồi thả, không kèm phím nào) | Mở / đóng menu ứng dụng (như nút `+` trên thanh bar) |
| `Super+Space` | Không dùng: để cho bộ gõ (fcitx5 đổi tiếng Việt / tiếng Anh, như bên KDE) |
| `Super+Enter` hoặc `Ctrl+Alt+T` | Mở terminal: tre-term (mục Terminal bên dưới); không mở được thì konsole (`terminal =` trong cấu hình để chọn khác) |
| `Super+1` / `Super+2` / `Super+3` | Desktop 1 / 2 / 3 |
| `Super+Shift+1` / `2` / `3` | Chuyển cửa sổ đang chọn sang Desktop 1 / 2 / 3 |
| `Super+M` | Chuyển cửa sổ sang desktop kế tiếp (1 → 2 → 3 → 1) |
| `Super+W` | Đóng cửa sổ |
| `Alt+Tab` | Về cửa sổ vừa dùng trước đó trên desktop đang xem; giữ Alt bấm Tab tiếp để lùi xa hơn, `Alt+Shift+Tab` đi ngược lại |
| `Super+mũi tên` | Chuyển tab (Desktop 1), chuyển ô (Desktop 2), cửa sổ trước/sau (Desktop 3) |
| `Super+kéo chuột trái` | Desktop 2: kéo cửa sổ sang ô khác (thả giữa ô để đổi chỗ, sát mép ô để chia ô đó). Desktop 3: di chuyển cửa sổ (nắm ở đâu cũng được) |
| `Super+Shift+kéo chuột trái` | Desktop 3: chia đôi màn hình như KDE: cửa sổ vào nửa có con trỏ, cửa sổ dưới con trỏ sang nửa kia (thả lên cửa sổ đang nửa màn hình thì chia đôi nửa đó). Kéo thanh tiêu đề rồi giữ Shift cũng được |
| `Super+kéo chuột phải` | Desktop 3: đổi cỡ từ góc/mép gần con trỏ nhất |
| `Super+Shift+mũi tên` | Desktop 2: đổi chỗ cửa sổ với ô bên cạnh. Desktop 3: xếp cửa sổ nửa trái/phải, phóng to, ghép thành một phần tư, thôi xếp |
| `Super+Ctrl+mũi tên` | Desktop 2: đổi cỡ ô đang chọn (khe gần nhất dời theo mũi tên, mỗi lần 5%) |
| `Super+F` | Desktop 2: ô đang chọn tạm chiếm cả màn hình, bấm lại để về các ô như cũ. Desktop 3: phóng to / thu về |
| `Super+V` | Mở / đóng lịch sử clipboard (như KDE) |
| `Super+L` | Khoá màn hình |
| `Super+Shift+L` | Khoá rồi tắt màn hình (chạy cả khi đang ở màn khoá) |
| `Print` | Mở Spectacle (trình chụp màn hình của KDE) |
| `Shift+Print` / `Super+Print` | Chụp cả màn hình / cửa sổ đang chọn |
| `Super+Shift+S` | Chụp một vùng (kéo chọn) |
| `Super+Ctrl+=` / `Super+Ctrl+-` / `Super+Ctrl+0` | Phóng to / thu nhỏ / về tỉ lệ mặc định |
| `Super+Shift+E` hoặc `Ctrl+Alt+Backspace` | Thoát phiên (không dùng được khi đang khoá) |
| `Ctrl+Alt+F2`… | Sang TTY khác (khi bị kẹt, kể cả lúc đang khoá) |

**Đo hiệu năng.** Compositor luôn ghi số liệu khung hình ~20 giây gần nhất (bộ đệm vòng cấp sẵn, mỗi
khung tốn ~90 ns, không ghi file) và đếm số lần mỗi app vẽ; chỉ tính khi hỏi:

```sh
tre --stats              # 10 giây gần nhất: khung/giây, lỡ nhịp, thời gian dựng cảnh (phần chép ảnh
                         # của app lên GPU, MB/giây), GPU xong sau CPU bao lâu, độ trễ, direct
                         # scanout, con trỏ phần cứng, app vẽ nhiều nhất, các lần giật
tre --stats --watch      # cập nhật mỗi giây (số liệu của giây vừa qua)
tre --stats --frames 50  # kèm 50 khung gần nhất
tre --stats --json       # dữ liệu thô
```

Thấy giật thì chạy ngay: số liệu của lúc giật vẫn còn. Giật nặng (lỡ từ 2 nhịp khi đang vẽ liên tục)
còn được ghi một dòng vào session.log (tối đa một dòng mỗi 5 giây). "Lỡ nhịp" chỉ tính khi compositor
còn thời gian: thay đổi tới khi chỉ còn dưới 2 ms tới lần làm mới kế tiếp (app gửi khung muộn) thì
không khung nào kịp, không tính.

**Nhịp vẽ.** Còn thay đổi chưa vẽ lúc màn hình vừa làm mới thì compositor đợi một lúc rồi mới vẽ
khung kế tiếp (để app kịp gửi khung mới), nhưng luôn chừa ít nhất 6 ms trước lần làm mới sau, nhiều
hơn nếu gần đây có lần dựng cảnh lâu hay GPU vẽ lâu (lần dựng lâu nhất cộng lần GPU lâu nhất sau khi
CPU xong cộng 1 ms, giảm một nửa mỗi giây; GPU đo bằng fence của khung, GPU không xuất được fence thì
chừa 3 ms): 60 Hz đợi 10 ms như trước, 100 Hz đợi 4 ms, 144 Hz gần như vẽ ngay. App vẽ bằng CPU
(Telegram, Konsole và app Qt Widgets, app GTK3) gửi ảnh trong bộ nhớ thường: compositor chép phần đã
đổi lên GPU đầu lần vẽ, một lần cho mọi lần app gửi từ lần vẽ trước, phần trùng nhau chỉ chép một
lần (Telegram mở chat có emoji động
gửi ~90 lần/giây, không theo nhịp màn hình; trước đây lần nào cũng chép, có lần chép không bao giờ
được hiện), và thời gian chép tính vào thời gian dựng cảnh. Cửa sổ ở desktop khác không chép tới khi
hiện. Cảnh y hệt khung đang hiện (app chỉ gửi tin không đổi gì trên
màn hình, như trả lời frame callback) thì không vẽ lại: trước đây mỗi khung video bị đưa lên hai lần
(video 24 khung/giây thành 48 lần/giây). Compositor báo cho từng app định dạng ảnh nào màn hình hiện
thẳng được (linux-dmabuf feedback, khi phần tử của app được hoặc suýt được đưa thẳng lên màn hình):
video, game toàn màn hình đổi sang định dạng đó và lên thẳng màn hình (direct scanout), không qua bước
dựng cảnh. App gửi buffer GPU mà GPU chưa vẽ xong thì compositor chưa nhận khung đó, chờ vẽ xong
mới nhận (như anvil, niri): app vẽ chậm chỉ làm khung của chính nó hiện trễ một nhịp, con trỏ và cửa sổ
khác vẫn đúng nhịp.

**TRE Performance** (`tre-perf`, trong menu ứng dụng): xem số liệu đó dạng biểu đồ, theo thời gian thật.

- *Frame interval*: mỗi khung là một cột phủ đúng khoảng thời gian từ khung trước tới nó, cao bằng
  khoảng cách đó; xanh là đúng nhịp, đỏ là lỡ nhịp (khối đỏ rộng, cao gấp đôi), vạch xám thấp là khung
  vẽ sau lúc rảnh hoặc thay đổi tới quá muộn (máy chỉ vẽ khi có thay đổi, không tính là giật). Vạch
  ngang ở 1 và 2 chu kỳ màn hình.
- *Render and present*: CPU dựng cảnh (cột xanh dương; phần chép ảnh của app lên GPU màu cam ở chân
  cột), GPU vẽ xong sau đó bao lâu (nối trên cột, xanh sẫm) và từ lúc đưa khung lên tới lúc màn hình
  hiện (chấm vàng). *Frames per second*: số khung mỗi giây.
- *Apps drawing*: mỗi app (cửa sổ) một dòng, mỗi lần app vẽ (commit) một vạch, thẳng hàng với biểu đồ
  phía trên: nhìn là biết lần giật nào trùng với lúc app nào vẽ. Bên phải là số lần vẽ mỗi giây.
- Rê chuột lên biểu đồ: dòng dưới cùng hiện chi tiết khung gần nhất (lúc nào, cách khung trước, lỡ mấy
  nhịp, CPU, chép bao nhiêu ảnh trong bao lâu, GPU, lúc hiện, số phần tử, con trỏ phần cứng / direct scanout, app nào vẽ ngay trước nó).
- Chọn màn hình (nút tên màn hình), khoảng 10 / 30 giây (hoặc phím `1` / `3`), `Space` tạm dừng để soi
  một lần giật, `Ctrl+S` / Save lưu 60 giây gần nhất ra `~/.local/state/tre/perf/trace-<giờ>.json`.
- `tre-perf --record giat.png` (hoặc `.json`): không mở cửa sổ, lấy ~30 giây gần nhất của phiên đang
  chạy rồi vẽ ra ảnh / lưu tệp, tiện gửi kèm khi báo lỗi.
- Tải giả của một app vẽ bằng CPU, để đo mà không cần màn hình lớn:
  `cargo run --release -p perf --example shm_load -- --scale 2 --rate 90 --damage full|row|emoji`
  (`--scale 2` trên màn 1080p cho ảnh cỡ 4K).

Cửa sổ chỉ vẽ lại khi có dữ liệu mới (4 lần mỗi giây) hay khi rê chuột, và chờ compositor hiện xong ảnh
trước mới vẽ tiếp (bị che, ở desktop khác hay đang tạm dừng thì không vẽ), nên gần như không làm lệch
số liệu đang đo; chính nó cũng hiện trong danh sách app vẽ (`tre-perf`). Compositor trả lệnh `trace`
mỗi lần tối đa 256 khung và 512 lần commit (app hỏi tiếp nếu còn), để lúc mở app vòng lặp của
compositor không phải ghi một khối dữ liệu lớn.

Log của phiên nằm ở `~/.local/state/tre/session.log` (lần trước: `session.log.old`).
Tự khởi động app (mở sau khi thanh bar vẽ khung đầu tiên, hoặc sau 10 giây nếu thanh bar chưa lên: vừa
vào phiên, đĩa còn nguội, fcitx5, cổng KDE, KDE Connect mở cùng lúc thì giành ổ cứng với thanh bar, như
KDE mở app sau khi panel đã lên; session.log ghi thanh bar hiện sau bao nhiêu giây):
- Theo chuẩn freedesktop: các mục trong `~/.config/autostart` và `/etc/xdg/autostart`, như khay cập
  nhật của CachyOS hay KDE Connect. Mục dành riêng cho desktop khác (`OnlyShowIn=KDE`…) thì bỏ qua;
  tắt một mục bằng file cùng tên có `Hidden=true` trong `~/.config/autostart`.
- Trình hiện thông báo `mako`, nếu máy có: cùng màu với thanh bar (cấu hình kèm theo ở
  `/usr/share/tre/mako.conf`; có `~/.config/mako/config` thì dùng file đó). Bấm thông báo để
  mở đúng chỗ trong app, bấm phải để ẩn.
- Trình hỏi mật khẩu polkit (bản KDE `polkit-kde-agent` nếu có, không thì bản GNOME, MATE, LXQt), để
  pkexec, Pamac, System Settings hỏi được mật khẩu: mục tự khởi động của nó chỉ dành cho KDE
  (`OnlyShowIn=KDE`), trước 0.43.0 trong TRE không ai mở nên pkexec báo "Error creating textual
  authentication agent". Đã có mục tự khởi động nào mở nó (ví dụ bản sao trong `~/.config/autostart`
  thêm `TRE` vào `OnlyShowIn`) thì không mở lần nữa.
- Bộ gõ `fcitx5` luôn được mở nếu máy có cài. Nếu phiên khác của bạn (Plasma ở VT khác) đang giữ
  fcitx5 thì phiên này lấy lại, để gõ được tiếng Việt.
- Thêm lệnh riêng: mỗi dòng một lệnh trong `~/.config/tre/autostart`.

Chữ của TRE và của mọi app khử răng cưa cùng một kiểu (compositor `domain/font_settings.rs`,
`app/session.rs`). Lúc vào phiên compositor lấy thiết lập chữ của KDE (`XftAntialias`, `XftSubPixel`,
`XftHintStyle` trong `kdeglobals`, chỉnh ở System Settings → Text & Fonts). KDE chưa đặt gì thì theo
cách xếp điểm con mà màn hình đầu tiên báo; màn không báo thì R, G, B ngang như terminal của Zed.
Thiết lập đó được chép sang chỗ từng loại app đọc:

| Chữ của | Đọc từ |
|---|---|
| TRE (thanh bar, thanh tiêu đề, màn khoá) | biến `TRE_TEXT_AA` (mục Chữ ở dưới) |
| app Qt (konsole, Dolphin), Chromium, Electron, mọi app đọc fontconfig | `~/.config/fontconfig/conf.d/90-tre-text.conf` |
| app GTK, Chromium, Electron (Brave, Slack, VS Code) | gsettings `org.gnome.desktop.interface` |
| app X11 (qua xwayland-satellite) | tài nguyên Xft (`xrdb`, chép vào lúc Xwayland mở) |

Đổi trong KDE thì có hiệu lực từ lần vào phiên sau. Đừng sửa tay tệp `90-tre-text.conf` (TRE ghi lại
mỗi lần vào phiên); muốn luật riêng thì thêm vào `~/.config/fontconfig/fonts.conf`, fontconfig đọc tệp
đó sau. Trong Plasma, Chromium đọc thẳng thiết lập KDE qua Qt; ở đây nó đọc qua GTK, thiếu gsettings
thì chữ bị khử răng cưa xám, mảnh hơn.

Trong phiên TRE, FreeType làm dày nét chữ (`FREETYPE_PROPERTIES`, giá trị ở
`font_settings::FREETYPE_DEFAULT`; compositor đặt cho mọi app nó mở và cho app mở qua D-Bus, systemd).
Qt chỉ chỉnh gamma khi trộn chữ của font dạng CFF; font TrueType (RobotoMono, Noto Sans) bị trộn thẳng
theo độ phủ nên chữ sáng trên nền tối mảnh hơn chữ của TRE và của Zed. Đo trên lapHP (RobotoMono Nerd
Font Medium 16 px, lượng mực của nét): Zed 681, konsole 625, konsole làm dày nét 683. Đã tự đặt
`FREETYPE_PROPERTIES` thì TRE giữ nguyên; muốn tắt làm dày nét thì `export
FREETYPE_PROPERTIES=autofitter:no-stem-darkening=1` trong `~/.zprofile`. Chữ của TRE và của Zed không
qua FreeType nên không đổi.

App Qt (konsole, Dolphin…) dùng theme, màu, font đã chọn trong KDE nếu máy có plasma-integration,
và gõ tiếng Việt qua fcitx5-qt.

Hộp chọn tệp, hộp "mở bằng…" của app GTK, Chromium, Electron và Flatpak là của KDE như trong Plasma
(xdg-desktop-portal dùng bản KDE theo `tre-portals.conf`, cần `xdg-desktop-portal-kde`), và
nổi giữa cửa sổ của app đã mở nó (giao thức xdg-foreign). Mở file theo app mặc định của KDE: ảnh
bằng Gwenview, thư mục bằng Dolphin, video bằng Haruna…; app bạn tự chọn (`~/.config/mimeapps.list`,
chỉnh trong System Settings của Plasma) vẫn được ưu tiên. App mặc định chỉ cho phiên TRE (KDE không
đổi theo) đặt trong `~/.config/tre-mimeapps.list` (phiên đặt `XDG_CURRENT_DESKTOP=TRE`), ví dụ
`inode/directory=tre-filemanager.desktop;` để mở thư mục bằng trình quản lý tệp khác.

Giao diện sáng / tối theo KDE: như Plasma, phiên đặt `XDG_CONFIG_DIRS` có `~/.config/kdedefaults` (bộ
màu, bộ biểu tượng, con trỏ của giao diện KDE đang chọn, ví dụ Breeze Dark) và chuyển nó cùng
`QT_QPA_PLATFORMTHEME=kde` cho các dịch vụ D-Bus/systemd. Cổng KDE lấy sáng / tối theo bảng màu Qt
của nó: thiếu `QT_QPA_PLATFORMTHEME` thì nó báo giao diện sáng, Brave, Chromium, app Electron hiện màu
sáng dù KDE đang dùng giao diện tối.

App GTK và app Wayland khác gõ tiếng Việt qua giao thức text-input v3. Chromium và app Electron
(Slack, VS Code, Discord…) chạy Wayland với `--enable-wayland-ime` mặc định dùng text-input v1
(KDE có, distro này không), nên cần thêm `--wayland-text-input-version=3`.

**Desktop 2 (tự chia ô).** Cửa sổ mới tự chia ô (luật ở mục "Luật chia ở Desktop 2"); ô đang chọn
có viền màu nhấn mảnh 0,3 px (khi có từ hai ô). Các ô nằm sát nhau, không có khe; viền vẽ đè lên mép
trong của ô, mảnh hơn một pixel thật thì vẽ một pixel nhạt theo đúng phần nó phủ (ở tỉ lệ 1 là một
pixel đậm 30%). Sắp lại các ô:

- `Super+Shift+mũi tên`: đổi chỗ cửa sổ đang chọn (cả nhóm tab của ô) với ô bên cạnh; các ô giữ
  nguyên cỡ;
- kéo cửa sổ bằng `Super+chuột trái`, hoặc kéo thanh tiêu đề của app tự vẽ (Brave, app GTK…): thả
  vào giữa ô khác để đổi chỗ, thả sát mép một ô (một phần tư phía ngoài) để chia ô đó và vào nửa phía
  mép ấy. Khung xanh mờ cho biết cửa sổ sẽ vào đâu. Kéo một tab ra mép chính ô của nó là tách tab đó
  thành ô riêng;
- `Super+Ctrl+mũi tên`: đổi cỡ ô bằng phím, khe gần nhất dời theo mũi tên (ô nở ra nếu khe ở cạnh
  phía mũi tên, co lại nếu cạnh đó sát mép màn hình); hay kéo khe bằng chuột, bấm đúp khe để chia đều;
- `Super+F` (hoặc nút phóng to, bấm đúp thanh tiêu đề của app): ô đang chọn tạm chiếm cả màn hình,
  các ô khác ẩn mà không đổi cỡ. Trong lúc đó `Alt+Tab`, mũi tên, tab trên thanh bar chuyển sang cửa
  sổ khác thì cửa sổ đó được phóng to. Bấm `Super+F` lần nữa (hay nút thu lại của app) để về các ô
  như cũ.

**Desktop 3 (cửa sổ tự do).** App mới mở ở cỡ nó tự chọn, đặt vào chỗ ít đè lên cửa sổ khác nhất
(màn hình trống thì ở giữa). Bấm vào cửa sổ nào thì nó lên trên cùng. Mỗi cửa sổ có thanh tiêu đề mảnh theo màu của distro
(foot, alacritty, kitty, app Qt, Chromium/Brave khi bật "Use system title bar and borders"…). App tự vẽ
thanh tiêu đề giữ thanh của chính chúng, không thêm thanh thứ hai: app GTK, Firefox, Chromium/Brave mặc
định, app Electron có thanh tiêu đề riêng (VS Code…):

- kéo thanh tiêu đề để di chuyển, bấm đúp để phóng to / thu về;
- nút thu nhỏ, phóng to, đóng bên phải; cửa sổ thu nhỏ vẫn có tab mờ trên bar, bấm để hiện lại;
- kéo sát ngoài mép hoặc góc cửa sổ (hay mép trên thanh tiêu đề) để đổi cỡ;
- `Super+kéo` ở bất kỳ đâu trong cửa sổ cũng di chuyển / đổi cỡ được;
- cửa sổ đang chọn có viền xanh mảnh;
- kéo cửa sổ chạm mép trái/phải màn hình: chiếm nửa màn hình; chạm gần góc: một phần tư; chạm mép
  trên (kể cả lên tới thanh bar): phóng to. Trong lúc kéo có khung xanh mờ cho biết cửa sổ sẽ vào
  đâu khi thả chuột;
- kéo một cửa sổ đang phóng to / nửa màn hình đi chỗ khác thì nó về cỡ cũ ngay dưới con trỏ;
- giữ `Shift` trong lúc kéo (`Super+Shift+kéo`, hay kéo thanh tiêu đề rồi nhấn `Shift`, như kéo vào ô
  của KDE): chia đôi màn hình theo cạnh dài hơn (màn hình ngang thì trái / phải), cửa sổ vào nửa có
  con trỏ, cửa sổ dưới con trỏ (nếu có) sang nửa còn lại; con trỏ ở chỗ trống thì chỉ cửa sổ đang
  kéo vào nửa đó. Thả lên một cửa sổ đang xếp (nửa màn hình, một phần tư) thì chia đôi ô của nó:
  đang có hai cửa sổ trái / phải, thả cái thứ ba lên nửa phải thành hai góc phải. Khung xanh mờ cho
  biết cửa sổ sẽ vào đâu (nhấn, nhả `Shift` là đổi ngay). Các cửa sổ vẫn tự do: chồng lên nhau, kéo,
  đổi cỡ như thường; kéo đi thì về cỡ cũ như cửa sổ nửa màn hình. Ô nhỏ quá (mỗi nửa dưới 160 px)
  thì không chia mà như kéo thường;
- `Super+Shift+mũi tên` làm điều tương tự bằng bàn phím, ghép được như KDE: đang nửa trái bấm `↑`
  thành góc trên trái, bấm `→` thành góc trên phải, đang phóng to bấm `↓` thì thu về;
- mép cửa sổ dính vào mép màn hình và mép cửa sổ khác khi kéo tới gần (trong vòng 10 px).

Chuyển cửa sổ sang desktop khác rồi quay lại thì nó về đúng chỗ cũ.

**Cửa sổ nổi (hộp thoại, cửa sổ cỡ cố định).** Hộp thoại (cửa sổ có cửa sổ cha) và cửa sổ không đổi
cỡ được (như JetBrains Toolbox, màn hình chờ của app) không thành tab hay ô mà nổi lên trên, hiện
trên cả ba desktop, luôn ở trên cửa sổ của desktop. Hộp thoại mở ở giữa cửa sổ cha. Cửa sổ nổi có
thanh tiêu đề, kéo, đổi cỡ, xếp nửa màn hình… như ở Desktop 3; trên thanh bar nó có tab ở desktop
đang xem (thu nhỏ rồi thì bấm tab để hiện lại). Bấm vào cửa sổ của desktop thì bàn phím về cửa sổ
đó, cửa sổ nổi vẫn hiện. Muốn đưa một cửa sổ nổi vào hẳn một desktop: `Super+Shift+1` / `2` / `3`.
session.log ghi mỗi lần một cửa sổ được cho nổi và vì sao.

**Terminal (`tre-term`).** `Super+Enter` mở tre-term, terminal của TRE ở repo riêng
[tre-term](https://github.com/PrimarchDatNT/tre-term) (gói `tre-term`): lõi alacritty_terminal và bộ
giao diện GPUI của Zed, chữ vẽ như terminal trong Zed, font và màu lấy từ thiết lập Zed. Phím tắt và
cách dựng xem README của repo đó. Không cài tre-term thì `Super+Enter` mở konsole; muốn terminal khác:
`terminal =` trong cấu hình.

**Menu ứng dụng.** Bấm nút `+` trên thanh bar hoặc phím Super (bấm một mình): ô tìm kiếm và danh sách
app của máy (file .desktop trong `/usr/share/applications`, `~/.local/share/applications`; app ẩn hay
dành riêng cho desktop khác thì không hiện). Gõ để tìm mờ như fzf (tên, loại app, từ khoá, tên chương
trình; không cần dấu: "trinh duyet" ra Trình duyệt; gõ tắt "ffx" ra Firefox, "tlht" ra Thiết lập hệ
thống; cú pháp của fzf: `^đầu`, `cuối$`, `'đúng-chữ`, `!loại-trừ`), mũi tên hoặc chuột để chọn, Enter
hoặc bấm để mở, Esc hoặc bấm ra ngoài để đóng. App chỉ chạy một bản (Slack, Telegram, Discord…) đang
mở thì nhảy về cửa sổ của nó, ở desktop nào cũng vậy; app mở được nhiều cửa sổ (tre-term, trình
duyệt) thì mở thêm cửa sổ mới. App hay mở đứng trước. App dòng lệnh (htop…) mở trong
terminal. Tìm mờ dùng thư viện nucleo-matcher (cách chấm điểm của fzf), chạy ngay trong thanh bar.
Menu mở ngay, không đọc đĩa lúc bấm: danh sách app đọc ở luồng nền lúc thanh bar mở (mỗi lần mở menu
đọc lại ở nền, app vừa cài hiện sau một chút), biểu tượng của mọi app cũng tìm trước ở nền, chỉ đọc
đĩa khi đĩa rảnh (bấm Super lúc nó chưa xong thì nó được đọc như thường; dòng nào chưa có biểu tượng
thì tạm hiện chữ cái đầu). Trên ổ cứng quay, lần bấm Super đầu tiên sau khi vào phiên trước đây phải
đợi vài giây.

**Đọc trước lúc vào phiên** (`tre-prefetch`, dịch vụ `tre-prefetch.service`, bật sẵn). Máy có ổ cứng
quay vào phiên lần đầu sau khi bật chậm vì đĩa còn nguội: compositor, thanh bar, app tự khởi động, font…
mỗi thứ đọc vài chục file rải khắp đĩa, mỗi lần nhảy đầu đọc mất 10–20 ms. Còn lúc màn đăng nhập chờ
gõ mật khẩu thì đĩa rảnh. Lần khởi động đầu, dịch vụ ghi lại (fanotify) các file được mở từ lúc các
ổ đĩa đã gắn (trước 0.42.0: từ lúc màn đăng nhập lên) tới 90 giây sau khi vào phiên, rồi hỏi
`mincore` đoạn nào của mỗi file đang nằm trong bộ nhớ đệm. Từ 0.42.0 file do màn hình đăng nhập mở (tiến trình của user màn đăng nhập, trước khi vào
phiên) vào một phần riêng, đọc trước tiên, và dịch vụ chạy ngay khi các ổ đĩa đã gắn (khoảng giây 10
trên lapHP) thay vì sau display-manager (giây 28): trên lapHP màn đăng nhập chạy ở giây 35 rồi chờ nạp
driver đồ hoạ (Mesa, LLVM khoảng 220 MB, ánh xạ nên đọc từng mẩu khi cần) 16 giây, hiện ở giây 56.
Với 0.42.0 (cùng lúc chỉnh riêng trên lapHP: màn đăng nhập thôi chờ mạng, hai dịch vụ của người dùng
chạy sẵn từ lúc bật máy dời ra sau 2 phút): màn đăng nhập chạy ở giây 30, nạp driver 9 giây, hiện ở
giây 40; vào phiên thì thanh bar hiện sau 1,7 giây thay vì 5,2. Từ 0.42.2 phần của màn hình đăng
nhập được đọc ở mức ưu tiên đọc đĩa thường (màn đăng nhập đang chờ chính các file đó), phần còn lại
vẫn ở mức thấp nhất. Bộ nhớ đệm có nhiều hơn phần chương trình cần: kernel đọc dư quanh mỗi chỗ được đọc (file
ánh xạ: cả `read_ahead_kb` quanh trang cần), file đã nằm sẵn trong RAM thì `mincore` thấy cả file. Nên
từ 0.40.0, trong lúc ghi, dịch vụ xem bảng trang của các tiến trình (`/proc/PID/pagemap`): trang thuộc
vùng ánh xạ của một file mà không tiến trình nào chạm tới thì không vào gói (trang đọc bằng `read`, và
64 KB đầu file, giữ như cũ). Đo trên lapHP: gói Brave cũ 761 MB, các tiến trình của Brave chỉ ánh xạ
362 MB trong đó; `code --list-extensions` ghi với đĩa nguội (lúc Brave, Zed đang mở): gói cũ 288 MB,
gói mới 124 MB, đọc trước xong trong 3,5–4,6 giây thay vì 7,3–7,6, app xong lúc 5,2–6,3 giây thay vì
7,7–8,1 (không đọc trước: 5,2 giây, app tự đọc 196 MB, phần lớn tuần tự). Các lần sau, lúc màn đăng nhập lên, nó đọc trước các đoạn đó: file cần sớm trước (tới 10 giây,
10–30 giây, sau đó), trong mỗi phần thì mở file theo thứ tự inode và đọc theo vị trí trên đĩa (FIEMAP),
để đầu đọc đi một chiều; ở mức ưu tiên đọc đĩa thấp nhất, từng đợt nhỏ, nên không làm chậm việc khác.
File đã đổi thì bỏ qua; đổi quá một phần tư (sau khi cập nhật máy), hay gói cũ hơn 30 ngày, thì lần
khởi động sau ghi lại. Phần đọc trước nằm trong bộ nhớ đệm (cột `buff/cache` của `free`), kernel bỏ được
bất cứ lúc nào, nên không chiếm RAM của app; nhưng máy đang thiếu RAM thì đọc thêm chỉ đẩy ra những thứ
đang được dùng. Nên từ 0.40.0 mỗi lần đọc trước (lúc vào phiên và lúc mở app) đọc nhiều nhất nửa phần
RAM còn dùng được (`MemAvailable`) lúc bắt đầu, file cần sớm nhất trước; không đọc, hay dừng giữa chừng
(kiểm trước mỗi đợt 8 MB), khi RAM còn dùng được dưới một phần tám RAM hay áp lực RAM (PSI `some avg10`)
từ 5% trở lên. Lý do được ghi cuối dòng báo cáo trong nhật ký của dịch vụ. Gói lớn nhất một phần tư RAM (tối đa 1,5 GB), ở `/var/lib/tre/prefetch` (chỉ
root đọc được). Ổ chứa `/` không phải ổ quay (SSD) thì dịch vụ thôi ngay. `sudo tre-prefetch status`
xem gói và lần đọc trước gần nhất, `sudo tre-prefetch forget` để lần sau ghi lại; tắt hẳn:
`sudo systemctl disable tre-prefetch`. Trên lapHP (ổ 5400 vòng), giả lập vào phiên với đĩa nguội:
thanh bar hiện sau 12,1 giây, có đọc trước thì 2,0 giây; tre-term mở xong lúc 9,2 giây, có đọc trước
thì 2,6 giây. Đọc trước 1 GB mất khoảng 30 giây. Cách này trước đây có ở systemd-readahead, ureadahead
(Ubuntu), Windows Prefetch. Mỗi lần `readahead` kernel chỉ đọc tới `read_ahead_kb` (hay `max_sectors_kb`)
của ổ, phần thừa bỏ đi, nên từ 0.39.0 đoạn dài được đọc từng phần (trước đó một file 322 MB chỉ được
đọc 8 MB đầu; từng phần 2 MB thì đủ 322 MB trong 4,9 giây trên lapHP).

**Đọc trước lúc mở app** (`tre-prefetch apps`, socket `tre-prefetch-apps.socket`, bật sẵn). Gói lúc
vào phiên chỉ có những gì được đọc trong 90 giây đầu; app mở sau đó (trình duyệt, editor) lần đầu sau
khi bật máy vẫn đọc nguội hàng trăm MB. Mở app từ menu ứng dụng thì compositor gửi `launch PID APP`
(APP: tên file .desktop) vào `/run/tre-prefetch.sock`; systemd mở dịch vụ khi có tin, rảnh 10 phút thì
nó thoát. App chưa có gói thì dịch vụ ghi lại các file tiến trình đó và con cháu của nó đọc trong 30
giây đầu (fanotify, cộng file chúng ánh xạ, xem mỗi giây); có gói thì đọc trước theo gói ngay lúc app
đang khởi động, theo thứ tự trên đĩa, ở mức ưu tiên đọc đĩa bình thường. Gói ở
`/var/lib/tre/prefetch/apps/APP`, lớn nhất một phần tám RAM (tối đa 768 MB); app được cập nhật (quá một
phần tư file đổi) hay gói cũ hơn 30 ngày thì lần mở sau ghi lại. Dịch vụ chỉ nhận tin về tiến trình của
chính người gửi. Từ 0.41.0 dịch vụ còn đếm số lần mở mỗi app (`/var/lib/tre/prefetch/launches`, điểm giảm một nửa sau
mỗi 7 ngày; gói ghi trước khi có sổ thì tính như một lần mở lúc ghi): lúc khởi động, đọc xong gói lúc
vào phiên thì `tre-prefetch.service` đọc tiếp gói của các app hay mở (điểm từ 0,5, tức mở trong khoảng
7 ngày qua), app hay mở nhất trước, cùng mức ưu tiên thấp nhất, tổng cộng với gói lúc vào phiên không
quá giới hạn của gói lúc vào phiên. Từ 0.41.1 gói các app đó được đọc ngay sau phần cần trong 30 giây
đầu sau khi vào phiên, trước phần còn lại: trên lapHP người dùng mở Brave 43 giây sau khi đăng nhập
(giây 122 sau khi bật máy), lúc đó 0.41.0 mới đọc xong gói lúc vào phiên (498 MB), tre-filemanager và
Zed, gói Brave (501 MB) vừa bắt đầu, nên Brave vẫn phải chờ đĩa 32 giây. Gói lúc vào phiên chỉ có những gì được đọc trong 90 giây đầu của
lần ghi: lần ghi trên lapHP Brave mở ở giây 330 nên không vào gói, lần khởi động sau mở Brave ở giây
133 thì phải đọc nguội gói 519 MB của nó (28 giây) đúng lúc chờ, trong khi gói cũ (có Brave) đã đọc
xong từ trước. Từ 0.44.0 terminal mở bằng phím tắt (Super+Enter, Ctrl+Alt+T) hay nút terminal trên thanh bar cũng
được báo, gói tên theo chương trình (`tre-term`) và gồm cả shell cùng những gì shell nạp lúc mở (tiến
trình con của terminal); trước đó chỉ app mở từ menu mới có gói. Trên lapHP zsh (manjaro-zsh-config,
zoxide, fzf) mất 0,7–1,0 giây khi file còn nguội, 0,1 giây khi đã trong RAM; tre-term 28,6 MB.
`sudo tre-prefetch status` liệt kê cả gói của từng app và các app sẽ được đọc trước
lúc khởi động, `sudo tre-prefetch forget APP`
(hay `--apps`) để ghi lại; launcher khác báo được bằng `tre-prefetch launch PID APP`. Trên lapHP, đĩa
nguội (file của app đẩy khỏi bộ nhớ đệm trước mỗi lần): Brave headless đọc xong lúc 10,2–11,3 giây, có
đọc trước thì 7,3–8,7 giây (Brave tự đọc 112–118 MB thay vì 362 MB); `code --list-extensions` 5,0 giây
thành 3,8–4,3 giây. Lợi ít với app mà file lớn đã liền trên đĩa (Brave: 322 MB trong 9 đoạn), vì đọc
nguội cũng gần như tuần tự; đọc trước xong rồi mới mở thì Brave khởi động trong 3,4 giây, nhưng tổng
thời gian không ngắn hơn.

**Spinner trên thanh bar lúc vừa vào phiên.** Bên trái khay ứng dụng, spinner `dots` của các công cụ
Node (ora, npm: ⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏, vẽ từng chấm nên không cần font có chữ braille) quay trong lúc
thanh bar còn đọc các phần của nó lúc mở: trạng thái máy (mạng, Bluetooth, âm lượng, pin), khay ứng dụng, danh sách app, biểu
tượng của menu ứng dụng, lịch sử clipboard. Xong hết thì tắt; đọc xong trong 0,3 giây (đĩa đã nóng) thì
không hiện; quá một phút cũng tắt.

**Trung tâm điều khiển.** Bấm nhóm biểu tượng trạng thái hoặc đồng hồ ở góc phải thanh bar. Nhóm này
có một biểu tượng mạng: đang cắm dây mạng thì là biểu tượng mạng dây (kể cả khi Wi-Fi cũng đang kết
nối), không thì là Wi-Fi và vạch sóng.

- ô Wi-Fi và Bluetooth: bấm vòng tròn để bật/tắt, bấm phần còn lại để mở danh sách. Trang Wi-Fi:
  bấm mạng để kết nối (mạng có khoá thì gõ mật khẩu ngay dưới, Enter), bấm mạng đang dùng để ngắt.
  Trang Bluetooth: kính lúp để tìm, bấm thiết bị để kết nối/ngắt, thiết bị mới thì ghép đôi;
- ô Night Light (vòng tròn để bật/tắt, phần còn lại mở trang của nó) và ô Clipboard (mở lịch sử
  clipboard), xem hai mục bên dưới;
- ô Display (ghi độ phân giải · tần số · tỉ lệ đang dùng): trang của nó chỉnh tỉ lệ (− / +), tần số
  quét và độ phân giải của từng màn hình ngay lúc đang chạy, như System Settings → Display của KDE
  (xem "Đổi chế độ hiển thị" bên dưới). Độ phân giải lớn hơn hẳn độ phân giải màn hình đề nghị ghi
  "Scaled by display": màn hình nhận rồi tự thu nhỏ, không nét hơn (TV 1080p nhận 4K);
- nút Accent cạnh ô Display (vòng tròn tô màu nhấn đang dùng): trang của nó chọn màu nhấn của theme (desktop đang xem,
  công tắc đang bật, thanh trượt, viền cửa sổ đang chọn, vạch chia ô, màn khoá…) trong bảng 10 màu,
  hoặc gõ mã màu vào ô Custom color (gõ chữ số là bắt đầu gõ, Ctrl+V dán mã vừa chép, Enter áp dụng,
  Esc thôi). Đổi là thấy ngay ở mọi phần, TRE nhớ vào file cấu hình (`accent = …`). Chữ, biểu tượng
  trên nền màu nhấn tự chọn tối hay sáng cho dễ đọc;
- thanh trượt âm lượng (bấm biểu tượng loa để tắt tiếng) và độ sáng màn hình; tình trạng pin.
  Kéo thanh trượt chỉ vẽ lại đúng thanh đó (mỗi thanh là một thành phần có state riêng, như
  composable của Compose), một lần mỗi loạt sự kiện chuột, không vẽ lại cả bảng: trên máy yếu
  (i5-2450M) một thanh mất 1,6 ms, cả bảng ~35 ms. Mức đọc lại từ máy giữa lúc kéo không kéo thanh lùi;
- ô "đang phát" khi có trình phát nhạc mở: ảnh bìa, tên bài, ca sĩ · app, nút bài trước / phát-dừng /
  bài sau (trình phát nào thì xem mục Phím phát nhạc bên dưới);
- lịch tháng (‹ › để xem tháng khác, bấm tên tháng để về tháng này);
- khoá, đăng xuất, ngủ, khởi động lại, tắt máy (ba nút sau phải bấm hai lần);
- `Esc` để lùi một trang hay đóng bảng, bấm ra ngoài bảng cũng đóng.

Bảng dùng công cụ có sẵn trên CachyOS: `nmcli` (NetworkManager), `bluetoothctl` (bluez-utils),
`wpctl` (wireplumber), logind. Máy thiếu thứ gì thì ô đó ghi "Unavailable".

**Khay ứng dụng chạy nền.** App chạy nền (Discord, Steam, Telegram, fcitx5, nm-applet…) hiện biểu
tượng trên thanh bar, bên trái nút clipboard và nút `+`, và trong mục "Background apps" của trung tâm điều khiển:

- bấm trái: mở cửa sổ của app, cửa sổ đang ở desktop khác thì nhảy sang đó (app chỉ có menu thì mở
  menu);
- bấm phải: menu của app hiện ngay trong trung tâm điều khiển (mục có dấu tích, nút chọn, menu con,
  `‹` hoặc `Esc` để lùi);
- bấm giữa và cuộn chuột: chuyển cho app, mỗi app hiểu một kiểu (ví dụ đổi âm lượng);
- app cần chú ý (tin nhắn mới…) có chấm xanh ở góc biểu tượng; app báo "không quan trọng" chỉ hiện
  (chữ mờ) trong trung tâm điều khiển.

Khay theo chuẩn StatusNotifierItem qua D-Bus (như KDE, waybar). Dịch vụ ghi danh
`org.kde.StatusNotifierWatcher` nằm ở compositor, sống suốt phiên (như KDE đặt trong kded chứ không
trong plasmashell): thanh bar mở lại thì app vẫn giữ biểu tượng; app Electron (Slack, Discord…) thấy
dịch vụ này biến mất là gỡ biểu tượng luôn, không ghi danh lại. Chạy thanh bar riêng mà máy chưa có
dịch vụ đó thì bar tự làm; máy đã có cái khác (KDE đang chạy) thì dùng chung cái đó. Biểu
tượng lấy từ ảnh app gửi, hoặc tìm theo tên trong theme biểu tượng (theme GTK đang chọn, rồi
breeze-dark, Papirus, Adwaita, hicolor; đặt `TRE_ICON_THEME` để chọn theme khác); biểu
tượng một màu ("-symbolic") được tô sáng cho hợp nền tối. Mỗi theme chỉ nhớ danh sách thư mục (theo
index.theme), không nhớ từng file, nên theme lớn như Papirus (300 nghìn file) không tốn RAM.

**Chụp màn hình.** Dùng Spectacle của KDE (gói `spectacle`): `Print` mở Spectacle, `Shift+Print`
chụp cả màn hình, `Super+Print` chụp cửa sổ đang chọn, `Super+Shift+S` kéo chọn một vùng; mọi chế
độ trong cửa sổ Spectacle cũng dùng được ("cửa sổ dưới con trỏ" lấy ngay cửa sổ đang có con trỏ,
không chờ bấm chọn). Spectacle trên Wayland chỉ chụp qua KWin, nên compositor tự làm dịch vụ D-Bus
`org.kde.KWin.ScreenShot2` giống KWin (`services/screenshot.rs`). Chưa quay video màn hình được.

**Thiết bị cắm vào.** Như Device Notifier của KDE: cắm điện thoại hay máy ảnh ở chế độ truyền tệp
(MTP / PTP) thì hiện thông báo "Pixel 6a connected", bấm vào để xem tệp trong máy bằng Dolphin
(`mtp:/`, cần `kio-extras`); cắm USB hay thẻ nhớ thì hiện tên ổ và dung lượng, bấm vào để gắn ổ
(`udisksctl`) rồi mở bằng trình quản lý tệp mặc định (`xdg-open`, như mở thư mục từ app khác).
Rút ra thì thông báo tự đóng. Chuột, bàn phím, điện thoại chỉ
bật gỡ lỗi (ADB) không báo. Thanh bar nghe udev (`services/devices.rs`), thông báo đi qua mako.

**Phím âm lượng và độ sáng.** Các phím trên bàn phím (loa to/nhỏ, tắt tiếng, tắt micro, độ sáng
màn hình) dùng được ngay, kể cả lúc đang khoá màn hình. Mỗi lần bấm hiện một bảng mức nhỏ ở giữa,
phía dưới màn hình, tự ẩn sau chưa đầy 2 giây; thanh trượt trong trung tâm điều khiển đổi theo.
Cách tính theo KDE (plasma-pa, PowerDevil), giữ phím thì lặp như niri:

- âm lượng: mỗi lần 5%, giữ `Shift` thì 1%; không vượt 100%. Còn tiếng thì bật tiếng, về 0% thì
  tắt tiếng. Phím tắt tiếng / tắt micro bật tắt loa / micro mặc định;
- độ sáng: 20 nấc, mỗi nấc 5% (37% → 40%), `Shift` thì 1%; màn hình chỉ có ít mức thì mỗi lần một
  mức; thấp nhất vẫn giữ đèn nền sáng một mức, không tắt hẳn;
- giữ phím tăng/giảm thì lặp lại theo nhịp lặp phím; máy không có loa hay màn hình không chỉnh được
  độ sáng thì bảng mức báo như vậy.

**Phím phát nhạc.** Phát/tạm dừng, dừng, bài tiếp, bài trước, tua tới/lui 5 giây điều khiển trình
phát nhạc đang mở (Spotify, Firefox, Chromium, mpv có mpv-mpris, VLC… mọi app có MPRIS), kể cả lúc
khoá màn hình. Bảng mức hiện tên bài, ca sĩ và tên app; bấm bài tiếp thì bảng đổi theo tên bài mới.
Có nhiều trình phát thì chọn như KDE: trình đang phát giữ quyền; trình đó dừng thì chuyển sang trình
khác đang phát; không ai phát thì giữ trình vừa dùng. Giữ phím tua thì tua liên tục; giữ phím bài
tiếp không nhảy liền nhiều bài. Ảnh bìa: ảnh trong máy (`file://`, Firefox, Chromium, mpv) đọc thẳng,
ảnh trên mạng (`https://`, Spotify) tải bằng `curl`; đọc được PNG và JPEG.

**Lịch sử clipboard** (như Klipper của KDE). `Super+V`, nút clipboard trên thanh bar (bên trái nút
`+`, như biểu tượng Klipper trong khay của KDE; bấm lần nữa để đóng) hoặc ô Clipboard trong trung tâm
điều khiển: 20 thứ chép gần nhất (chữ, tệp đã chép, ảnh PNG), mới nhất trên cùng, có dấu ✓ là thứ
đang trong clipboard.

- gõ để tìm (không cần dấu: "tieng" ra "tiếng"; tệp tìm theo đường dẫn), mũi tên lên xuống để chọn,
  `Enter` hoặc bấm vào một mục để đặt lại nó vào clipboard (rồi `Ctrl+V` trong app), `Delete` hoặc
  nút × để xoá một mục, "Clear history" (bấm hai lần) để xoá hết trừ mục đã ghim; `Esc` xoá chữ đang
  tìm, bấm lần nữa để đóng;
- giữ đủ các định dạng app đưa ra lúc chép (như Klipper): HTML (dán vẫn còn chữ đậm, link), danh sách
  tệp (chép tệp trong Dolphin, chọn lại trong lịch sử rồi dán vào Dolphin vẫn ra tệp; mục hiện tên tệp
  và thư mục), RTF, JSON, XML…, mỗi định dạng tối đa 1 MB;
- rê chuột lên một mục (hay chọn bằng phím) hiện các nút: ☆ ghim (mục đã ghim có sao vàng, không bị
  đẩy ra khi lịch sử đầy và không tính vào số mục, "Clear history" không xoá; có lọc All / Starred
  khi có mục đã ghim), mã QR (mục chữ: quét bằng điện thoại để chuyển chữ, link sang máy khác; nút
  "Copy as image" hoặc `Ctrl+C` chép mã ra ảnh), ✎ sửa chữ của mục (`Enter` hoặc `Ctrl+S` lưu,
  `Shift+Enter` xuống dòng, `Esc` huỷ; sửa mục đang trong clipboard thì clipboard đổi theo), × xoá;
- số mục giữ: `clipboard-history = 50` trong file cấu hình (1 tới 2048, mặc định 20), áp dụng khi thanh
  bar mở lại;
- app vừa chép rồi đóng vẫn dán được: clipboard trống thì bar đặt lại thứ mới nhất (Klipper cũng
  vậy). Đăng nhập lại, clipboard có sẵn thứ chép cuối của lần trước;
- tệp chép bằng app KDE dùng KSystemClipboard (nút "Copy to Clipboard" của Spectacle sau khi lưu ảnh):
  app chỉ có danh sách tệp mà vẫn báo có chữ và gửi chữ rỗng. Bar lấy đường dẫn tệp làm chữ của mục, và
  giữ clipboard thay app, nên dán vào terminal, ô chữ ra đường dẫn, dán vào Dolphin vẫn ra tệp;
- thứ chép từ trình quản lý mật khẩu (KeePassXC… đánh dấu bằng `x-kde-passwordManagerHint`) không
  bao giờ được lưu; chữ dài quá 512 KB, ảnh quá 24 MB cũng không lưu;
- lưu ở `~/.local/state/tre/clipboard/` (chỉ chủ máy đọc được), xoá thư mục này là mất hết.

Compositor có giao thức data-control (ext và wlr), nên `wl-copy`, `wl-paste`, cliphist… dùng được;
và có vùng chọn để dán bằng nút giữa chuột (primary selection) như KDE.

**Night Light** (như KDE). Ban đêm màn hình ngả vàng cho đỡ chói. Ô Night Light trong trung tâm điều
khiển để bật/tắt (màu chuyển dần trong hơn một giây); trang của nó có thanh trượt nhiệt độ màu (1000 K
vàng đậm tới 6500 K không đổi màu, mặc định 4500 K) và lịch đang dùng.

- Lịch lấy từ Night Light của KDE (System Settings, file `~/.config/kwinrc`): luôn bật, giờ cố định,
  hoặc từ lúc mặt trời lặn tới lúc mọc ở vị trí KDE đã biết; lúc chuyển giữa ngày và đêm màu đổi dần
  trong 30 phút (hoặc thời gian đặt trong KDE). Chưa từng đặt trong KDE thì bật lên là ngả vàng luôn.
  Đặt lịch riêng cho phiên này bằng dòng `night-light = …` trong file cấu hình (bên dưới).
- Bật/tắt và nhiệt độ chọn ở đây được nhớ (`~/.local/state/tre/night-light`), không đổi
  thiết lập của KDE.
- Đổi màu bằng bảng gamma của card màn hình (như KDE), nên ảnh chụp màn hình không bị ngả vàng. Chỉ
  có khi chạy thẳng trên phần cứng; chuyển sang TTY khác hay thoát phiên thì màu trở lại như cũ.

**Cấu hình** (không bắt buộc), file `~/.config/tre/config`, đọc lúc vào phiên:

```text
scale = 1.5              # tỉ lệ cho mọi màn hình; "auto" (mặc định) = tự đoán theo cỡ màn hình
scale.HDMI-A-1 = 1       # riêng một màn hình (tên màn hình có trong session.log)
lock-after = 10          # khoá sau chừng này phút không dùng; 0 = không tự khoá
lock-command = swaylock  # dùng chương trình khoá khác thay cho tre-lock
terminal = foot          # terminal mở bằng Super+Enter / Ctrl+Alt+T (mặc định tre-term, rồi konsole), kèm tham số được
gaps = 4                 # khe giữa các ô ở Desktop 2 (px); mặc định 0 (các ô sát nhau)
mode = auto              # chế độ màn hình; "auto" (mặc định) = độ phân giải màn hình đề nghị, tần số
                         # quét cao nhất; "preferred" = đúng chế độ màn hình đề nghị (thường 60 Hz)
mode.HDMI-A-1 = 2560x1440@75   # riêng một màn hình: độ phân giải, tần số (Hz) gần nhất; bỏ "@…" = cao nhất
night-light = 19:00-06:00      # lịch Night Light: "always" (luôn bật), "sun" (mặt trời lặn tới mọc, cần
                               # vị trí trong Night Light của KDE) hoặc giờ; mặc định theo KDE
clipboard-history = 50         # số mục lịch sử clipboard giữ (1 tới 2048, mặc định 20; mục ghim không tính)
accent = 3daee9                # màu nhấn của theme (mã màu, không viết dấu # vì # mở đầu ghi chú);
                               # mặc định 41c77c (xanh lá). Trang Accent của trung tâm điều khiển ghi dòng này
```

**Màu nhấn** đổi được lúc đang chạy: trang Accent trong trung tâm điều khiển, hoặc từ terminal:

```sh
tre --accent             # màu đang dùng và bảng màu chọn sẵn
tre --accent blue        # chọn theo tên trong bảng
tre --accent 3daee9      # hay mã màu bất kỳ (#3daee9, #3ae cũng được)
```

**Đổi chế độ hiển thị, tỉ lệ lúc đang chạy** (như System Settings → Display của KDE, không cần
đăng xuất): trang Display trong trung tâm điều khiển, hoặc từ terminal:

```sh
tre --output                                         # các màn hình: chế độ đang dùng, mọi chế độ nhận
                                                     # (* là chế độ màn hình đề nghị, [ ] là đang dùng)
tre --output HDMI-A-1 --mode 3840x2160@30 --scale 2  # đổi; chỉ cắm một màn hình thì bỏ tên được
tre --output --scale 150%                            # chỉ đổi tỉ lệ
tre --output --mode auto --scale auto                # về tự chọn, bỏ thiết lập riêng
```

Đổi chế độ thì bấm Keep (trên trang Display) hay Enter (trong terminal) trong 15 giây để giữ
(`--yes`: giữ luôn); không bấm thì màn hình tự quay lại chế độ cũ, phòng khi TV báo "no signal". Giữ rồi thì TRE nhớ cho **màn hình đó** (theo EDID, ở
`~/.config/tre/outputs.json`), không theo cổng: TV 4K và màn 2K cắm cùng cổng HDMI vẫn giữ chế độ,
tỉ lệ riêng. Chỉ đổi tỉ lệ thì nhớ luôn. Lúc cắm màn hình vào, chế độ lấy theo thứ tự: `mode` trong
file cấu hình, TRE đã nhớ, KDE đã lưu, chế độ để TV không cắt mép, tự chọn; tỉ lệ cũng vậy (trừ TV).

**Tần số quét.** Nhiều màn hình 75/100/144 Hz vẫn đề nghị chế độ 60 Hz, nên compositor tự chọn tần
số cao nhất ở độ phân giải đề nghị (ví dụ 2560×1440: 100 Hz thay vì 59,95 Hz). Chế độ đang dùng và
các tần số có sẵn ghi trong session.log. Card không bật được chế độ đó thì tự lùi về chế độ màn hình
đề nghị; màn hình báo "out of range" hay nháy thì đặt `mode = preferred` hoặc một tần số thấp hơn.

**Màn hình đã chỉnh bên KDE.** Màn hình (hay TV) đã chỉnh độ phân giải, tỉ lệ trong System Settings →
Display của Plasma thì cắm vào phiên này cũng ra như vậy: compositor nhận ra màn hình theo EDID như
KWin và đọc `~/.config/kwinoutputconfig.json` (cả chế độ KDE ghi dạng thông số quét `cvt`). `mode` hay `scale` đặt trong file cấu hình ở trên vẫn
được ưu tiên. Rút màn hình thì thanh bar chuyển sang màn hình còn lại, hoặc chờ màn hình cắm vào sau.
Cổng báo rút rồi cắm lại đúng màn hình đó trong 1,5 giây (màn hình mini, TV hay tự ngắt tín hiệu cắm
một lần sau khi nhận hình) thì coi như chưa rút: không tắt, không đặt lại chế độ, app không thấy gì.

**TV cắt mép hình (overscan).** Nhiều TV phóng to hình vào từ HDMI vài phần trăm khi nhận chế độ video
chuẩn (720p, 1080p): mất một phần thanh bar, mép cửa sổ. TV nào ghi trong EDID là luôn hiện đủ chế
độ kiểu máy tính (như 1366×768) mà có thể cắt chế độ video, thì compositor dùng chế độ máy tính cùng
khuôn hình đó, thường cũng là độ phân giải thật của tấm nền (TV "HD ready" 32" đề nghị 720p nhưng
tấm nền 1366×768): hình vừa khít, chữ nét hơn. session.log ghi "TV không cắt mép". Chỉ áp dụng khi
chưa đặt `mode` trong cấu hình, chưa chọn trên trang Display (hay `tre --output`) và chưa chọn độ
phân giải khác trong KDE (KDE tự lưu chế độ TV đề nghị cho mọi màn hình nó từng thấy: cái đó không tính). Vẫn bị cắt thì tắt trong menu hình
ảnh của TV (Panasonic: "16:9 Overscan" → Off; hãng khác: "Just Scan", "Screen Fit", "Full Pixel").

**Màn hình tỉ lệ cao (HiDPI).** Lúc cắm màn hình, compositor tính mật độ điểm ảnh từ cỡ (mm) và độ
phân giải rồi chọn tỉ lệ theo bậc 0,25 (ví dụ laptop 14" 2880×1800 → 1,75; 13,3" Full HD → 1,25;
màn 27" 2K → 1). Tỉ lệ đã chọn ghi trong session.log; chưa vừa mắt thì thử bằng phím
`Super+Ctrl+=`/`-` (tạm thời, tới lúc cắm lại), rồi nhớ bằng `tre --output --scale …`. App mới (GTK4,
Qt6, Firefox, Chromium, foot) vẽ sắc nét ở cả tỉ lệ lẻ; app cũ vẽ ở tỉ lệ nguyên lớn hơn rồi được
thu nhỏ. Thanh bar và màn khoá luôn nét.

**Khoá màn hình.** `Super+L`, nút ổ khoá cạnh đồng hồ, hoặc tự khoá sau 10 phút không dùng (trừ khi
app đang hiện xin giữ màn hình, như trình xem video). Gõ mật khẩu đăng nhập rồi Enter; `Esc` xoá
những gì đã gõ. Màn khoá kiểm tra mật khẩu qua PAM (`/etc/pam.d/tre-lock`, giống swaylock).
Lúc khoá, compositor không vẽ gì của app và không gửi phím chuột cho app; chương trình khoá có chết
thì màn hình vẫn che, bấm một phím bất kỳ để mở lại nó.

**Tắt màn hình.** Nút màn hình gạch chéo trong hàng nút nguồn (bảng điều khiển), `Super+Shift+L`, hoặc
lệnh IPC `{"cmd":"screen_off"}` (chạy cả khi đang khoá): khoá màn hình, khoá xong thì tắt hẳn màn hình kể cả đèn nền (DPMS
off), máy vẫn chạy (`state/screen_power.rs`). Bấm phím, rê hay bấm chuột, chạm bàn di, gập mở máy thì
sáng lại ở màn khoá; phím bấm để đánh thức không gõ vào ô mật khẩu. Chuột, bàn di chỉ làm sáng lại
sau 2 giây kể từ lúc tắt: bấm nút bằng bàn di thì lúc nhấc ngón tay nó còn báo chuyển động. Phím âm
lượng và phím trình phát nhạc vẫn chạy mà không bật màn hình, để nghe nhạc lúc tắt màn hình.

Hạn chế hiện tại: chỉ dùng GPU chính; màn hình thứ hai đặt bên phải nhưng desktop chỉ nằm trên màn
hình đầu; chưa tự khoá trước khi máy ngủ (gập máy); chưa có chia sẻ màn hình. Khay: chưa hiện chú
thích khi rê chuột lên biểu tượng, chưa vẽ biểu tượng nhỏ cạnh mục menu, không hỗ trợ khay kiểu X11
cũ (XEmbed). Phím bàn phím: chưa có đèn bàn phím; chỉnh độ sáng một màn hình (đèn nền laptop), chưa
chỉnh màn hình rời qua DDC. Ô "đang phát": chưa có thanh thời gian (đang ở phút nào, kéo để tua),
chưa bấm vào để mở cửa sổ trình phát. Lịch sử clipboard: chỉ giữ chữ và ảnh PNG (chữ có định dạng
dán lại thành chữ thường), không lưu vùng chọn để dán bằng nút giữa chuột. Night Light: chưa tự dò
vị trí (dùng vị trí KDE đã lưu), chưa chỉnh lịch ngay trong trung tâm điều khiển.

## Compositor

Compositor là phần quản lý cửa sổ thật: nhận cửa sổ từ app, quyết định vị trí và kích thước,
vẽ lên màn hình, chuyển bàn phím/chuột cho đúng app. Tự viết trên Smithay; khi cần sẽ tham khảo
code của niri.

Đã có:

- Hai backend: chạy lồng trong một cửa sổ (winit) để phát triển, hoặc chạy thẳng trên phần cứng
  (udev: DRM/KMS, libinput, libseat) như một desktop thật, tự vẽ con trỏ theo theme xcursor. Phiên
  mở trên một VT chưa hiện thì chờ tới lượt rồi mới lấy màn hình. Đã chạy trên máy thật: laptop HP,
  Intel HD Graphics 3000 (2011), màn 1366×768.
- Gõ tiếng Việt qua input-method v2 + virtual-keyboard (fcitx5 cần cả hai) và text-input v3; app
  X11 qua xwayland-satellite; app vẽ bằng GPU qua dmabuf.
- App X11 mở khi cần, như niri (`services/xwayland.rs`): lúc vào phiên compositor chỉ giữ số DISPLAY
  và mở sẵn socket X11; app X11 đầu tiên kết nối thì mới mở xwayland-satellite (đưa nó socket đã mở,
  `-listenfd`), chép tài nguyên Xft vào rồi bảo fcitx5 nối vào X (D-Bus `OpenX11Connection`, để app
  X11 gõ được qua XIM). fcitx5 vì thế được mở không kèm `DISPLAY`: thấy `DISPLAY` là nó nối vào X ngay
  và Xwayland lại mở luôn lúc vào phiên. Không dùng app X11 thì không tốn RAM cho Xwayland (đo trên
  lapHP: xwayland-satellite và Xwayland khoảng 85 MB). xwayland-satellite thoát thì chờ app X11 kế
  tiếp; bản cũ hơn 0.7 (chưa có `-listenfd`) thì mở ngay lúc vào phiên như trước.
- Gói kèm một bản xwayland-satellite có vá (`/usr/lib/tre/xwayland-satellite`, dùng trước bản trong
  `PATH`; bản vá và lý do ở `packaging/xwayland-satellite/`). Bản gốc bỏ qua yêu cầu phóng to
  (`_NET_WM_STATE_MAXIMIZED_*`) và thu nhỏ (`WM_CHANGE_STATE`) của app X11, nên nút phóng to / thu
  nhỏ do app X11 tự vẽ (Android Studio, app JetBrains…) không làm gì ở Desktop 3. Bản vá chuyển
  chúng thành yêu cầu xdg-shell, báo lại trạng thái phóng to cho app, và đọc trạng thái phóng to app
  ghi sẵn trước khi hiện cửa sổ (Android Studio mở lại phóng to như lần trước).
- presentation-time: báo app khung hình của nó lên màn hình lúc nào và chu kỳ làm mới bao nhiêu, theo
  mốc vblank của phần cứng. Chromium, Electron (Brave, Slack, VS Code…) dựa vào đó để vẽ đúng nhịp
  màn hình; thiếu thì chúng vẽ 60 hình/giây cả trên màn 100 Hz và chuyển động bị giật.
- Chỉ vẽ khi có thay đổi (app vẽ khung mới, bàn phím/chuột, thanh bar ra lệnh, xếp lại cửa sổ…),
  tối đa theo tần số quét của màn hình; không ai làm gì thì compositor không tốn CPU.
- Desktop 1 và Desktop 2 xếp cửa sổ bằng `layout::Tabs` và `layout::TileTree`.
- Nút thu nhỏ của app: cửa sổ tự do (Desktop 3, lớp nổi) ẩn đi, bấm tab trên thanh bar để hiện lại;
  ở Desktop 1 chuyển sang tab dùng gần nhất (tab vẫn ở trên thanh bar); một ô ở Desktop 2 hay tab
  duy nhất thì cửa sổ vẫn hiện. App như Brave, Slack không còn đứng hình sau khi bấm thu nhỏ.
- App xin phóng to trước khi cửa sổ hiện (nhớ lần trước đang phóng to): ở Desktop 3 cửa sổ mở phóng to
  sẵn, bỏ phóng to thì về một cỡ vừa phải (`state/desks.rs`, `maximize_on_place`).
- Desktop 3 xếp bằng `layout::Floating`: cửa sổ chồng lên nhau, bấm để đưa lên trên, kéo di chuyển
  và đổi cỡ (theo yêu cầu của app hoặc phím chính + chuột), kéo mép trái/trên thì mép đối diện đứng
  yên, phóng to / thu nhỏ, nhớ chỗ khi chuyển đi rồi quay lại.
- Thanh tiêu đề và viền do compositor vẽ (`state/decor.rs`, `render/decorations.rs`, `ui/titlebar.rs`)
  cho app dùng xdg-decoration: ảnh
  vẽ bằng textrender đúng tỉ lệ màn hình, chỉ vẽ lại khi tên hay trạng thái đổi; chen vào đúng thứ
  tự chồng khi ghép cảnh (`render/elements.rs`). Con trỏ đổi hình (co giãn, di chuyển) cả trên máy thật, lấy
  từ theme xcursor.
- Xếp cửa sổ tự do vào ô (`layout::Snap`: phóng to, nửa, một phần tư) bằng cách kéo chạm mép hoặc
  bằng phím, có khung xem trước; ô tính lại theo vùng màn hình mỗi lần (đổi tỉ lệ, bar đổi cỡ vẫn
  khít); mép dính; đặt cửa sổ mới vào chỗ ít đè nhất.
- Báo app biết nó đang được xếp sát cạnh (tiled) để app bỏ bóng đổ, bo góc.
- Bấm chuột vào cửa sổ để chọn.
- Kéo khe giữa hai ô ở Desktop 2 để đổi tỉ lệ (vùng bắt rộng 3 px mỗi bên chỗ hai ô giáp nhau):
  con trỏ đổi thành mũi tên co giãn, khe hiện vạch xanh, cửa sổ hai bên co giãn ngay khi kéo (mỗi ô giữ tối thiểu 120 px). Bấm đúp vào khe để chia
  đều hai ô đó. Đổi cỡ bằng phím (`layout::TileTree::resize_dir`), đổi chỗ hai ô (`swap_dir`), kéo
  cửa sổ sang ô khác (`drop_target` / `apply_drop`, kéo bằng `input::grabs::TileMoveGrab`), phóng to
  tạm một ô (`Desks::zoomed`: app được báo trạng thái maximized), viền quanh ô đang chọn
  (`render::decorations::TileRing`, vẽ đè lên mép trong của ô).
- Menu của app (chuột phải, menu thả xuống) giữ chuột và bàn phím: bấm ra ngoài thì menu đóng,
  phím mũi tên và Enter đi vào menu.
- Xin app không tự vẽ thanh tiêu đề và viền (xdg-decoration, chế độ server-side) để các ô gọn.
  App GTK vẫn tự vẽ, nhưng bỏ bóng đổ và bo góc nhờ trạng thái tiled. App nói rõ muốn tự vẽ
  (client-side: Chromium, Brave, Electron có thanh tiêu đề riêng) thì được tự vẽ, như KWin.
- Layer-shell: thanh bar giữ riêng dải trên cùng, cửa sổ xếp vào phần còn lại (tính từ vùng
  bar giữ, không cố định). Không có bar thì cửa sổ dùng cả màn hình.
- IPC cho bar: compositor mở socket `$XDG_RUNTIME_DIR/tre-<wayland>.sock`, đặt đường dẫn
  vào biến `TRE_SOCKET`, gửi danh sách cửa sổ mỗi khi có thay đổi (mở, đóng, đổi tiêu đề,
  đổi desktop) và nhận lệnh từ bar: chuyển desktop, chọn cửa sổ, đóng cửa sổ, mở terminal.
- Tự mở thanh bar nằm cạnh file chạy của compositor. Thanh bar sập (hay bị tắt) thì mở lại ngay;
  sập liên tục ngay sau khi mở thì chờ lâu dần (1, 2, 4… tối đa 30 giây). Chương trình mở từ
  compositor (terminal, màn khoá, autostart) thoát thì được dọn, không thành tiến trình zombie.
- HiDPI: tỉ lệ tự đoán theo cỡ màn hình hoặc đặt trong cấu hình, đổi được lúc đang chạy; báo cho app
  qua fractional-scale (tỉ lệ lẻ) và preferred_buffer_scale (tỉ lệ nguyên); con trỏ và vạch trên
  khe vẽ đúng cỡ ở mọi tỉ lệ.
- Toàn màn hình (xdg-shell fullscreen: video, F11 trong trình duyệt, lớp phủ chọn vùng của
  Spectacle): cửa sổ phủ cả màn hình, che thanh bar (menu ứng dụng, bảng âm lượng vẫn hiện), các
  cửa sổ khác của desktop đó tạm ẩn mà không bị đổi cỡ, bàn phím vào cửa sổ đó.
- Cửa sổ mới chỉ được xếp vào chỗ ở lần commit đầu, khi đã biết nó là hộp thoại, cửa sổ cỡ cố
  định hay xin toàn màn hình: các ô khác ở Desktop 2 không co lại rồi giãn ra.
- App mở cửa sổ đúng cỡ màn hình (bộ ArtCraft: GridCraft, WordCraft… lấy cỡ màn hình làm cỡ mặc
  định): ở Desktop 3 cửa sổ được phóng to cho vừa phần dưới thanh bar; cửa sổ chỉ to hơn một chiều
  thì được xin thu lại cho vừa, như KWin. Riêng app X11, xwayland-satellite xin toàn màn hình cho
  mọi cửa sổ mở ra đúng cỡ màn hình (kiểu toàn màn hình của game X11 cũ). Như KWin, compositor chỉ
  coi cửa sổ không viền là toàn màn hình; cửa sổ X11 xin có viền thì được phóng to, vẫn có thanh
  tiêu đề và thanh bar (`wayland/xdg_shell.rs`, `keeps_initial_fullscreen`).
- xdg-activation: app xin đưa cửa sổ ra trước thì sang desktop chứa nó và chọn nó, nhưng chỉ khi
  người dùng muốn (vừa bấm vào thanh bar, app mở từ menu ứng dụng, hoặc app đang giữ bàn phím),
  để app không tự giành bàn phím (`state/launch.rs`).
- Khoá màn hình qua ext-session-lock: chỉ báo "đã khoá" khi mọi màn hình đã hiện khung che kín; chỉ
  chương trình đang giữ khoá mới mở được (chương trình khác xin mở hộ hoặc xin hiện màn khoá giả thì
  bị ngắt kết nối); tự khoá khi không dùng máy, tôn trọng idle-inhibit.
- Clipboard: data-device, primary selection (dán bằng nút giữa chuột), ext-data-control và
  wlr-data-control cho trình quản lý clipboard. App giữ clipboard thoát thì báo ngay cho mọi bên là
  clipboard trống (Smithay chỉ biết khi focus đổi), để thanh bar đặt lại thứ mới nhất.
- Night Light: bảng gamma của card cho mọi màn hình (`state/night.rs`, luật ở
  `domain/night_light.rs`: lịch, giờ mặt trời mọc/lặn, màu theo nhiệt độ), đặt lại khi cắm màn
  hình hay quay lại từ TTY khác, trả màu gốc khi nhường màn hình.

Chạy trên Linux (cần một phiên desktop đồ hoạ, và một terminal Wayland như foot hoặc alacritty):

```sh
cargo build -p bar && cargo run -p compositor   # phím chính là Alt, vì desktop bên ngoài giữ Super
cargo run -p compositor -- --mod super          # dùng phím Super
cargo run -p compositor -- -c foot              # mở sẵn một app
cargo run -p compositor -- --no-bar             # không mở thanh bar
```

Biểu tượng trên tab là hình chính app cài (theo `Icon=` trong file .desktop của app, tìm trong hicolor
và /usr/share/pixmaps trước), không có thì của Papirus, cuối cùng là biểu tượng chung
`application-default-icon`; `tre-bar --icon-for <app_id>` in ra file tab dùng. Menu ứng dụng tìm
theme đang dùng trước (Papirus vẽ lại biểu tượng của app). Biểu tượng app (tab, menu) không lấy từ
thư mục `Context=Status` của theme: đó là biểu tượng khay một màu, có khi trùng tên app (Papirus có
`panel/file-manager.svg`). App vừa cài, hoặc cài biểu tượng sau khi cửa sổ đã mở, đang chỉ có biểu
tượng chung thì được tìm lại khi app mở cửa sổ mới, hoặc khi mở menu ứng dụng: không cần mở lại thanh bar.

Thanh bar: bấm biểu tượng desktop (tab, chia ô, tự do: Desktop 1, 2, 3) để chuyển desktop, bấm tab
để chọn cửa sổ (tab có biểu tượng của app, tên app và PID, không ghi tiêu đề cửa sổ cho gọn), bấm
biểu tượng đóng trên tab, bấm `+` để mở menu ứng dụng. Nhiều cửa sổ quá, không đủ chỗ: tab bỏ PID và
rút tên app ngắn lại, rồi chỉ còn biểu tượng (như thanh tác vụ của KDE); vẫn không đủ thì dải tab
cuộn được (như thanh tab của Firefox): hai đầu có nút `‹ N` / `N ›` ghi số tab đang ẩn mỗi bên (mờ khi
bên đó hết tab ẩn). Lăn chuột trên dải tab để trượt từng tab, bấm nút để trượt một trang, bấm phải
vào nút để xem mọi cửa sổ của desktop đang xem trong trung tâm điều khiển (tên app, tiêu đề, PID;
bấm để chuyển tới, × để đóng). Cửa sổ vừa được chọn (Alt+Tab, phím tắt) thì dải tab tự trượt tới tab
của nó. Tab của cửa sổ đang chọn luôn vẽ đủ (tên app, PID, nút đóng) dù các tab khác đã thu gọn, như
tab của Chrome. Bấm chuột giữa vào một tab để đóng cửa sổ đó (như tab của trình duyệt); bấm phải vào
một tab để mở menu của nó ngay dưới tab: tên app, PID, tiêu đề cửa sổ, chuyển sang desktop khác, thu
nhỏ (cửa sổ ở Desktop 3), đóng, đóng mọi cửa sổ của app đó.

Phím tắt (giữ phím chính): `1`/`2`/`3` chuyển desktop, `Shift+1/2/3` chuyển cửa sổ sang desktop
đó, `Enter` mở terminal, `W`/`Q` đóng cửa sổ, `M` chuyển cửa sổ sang desktop kế tiếp, kéo chuột
trái/phải để di chuyển/đổi cỡ cửa sổ ở Desktop 3, mũi tên chuyển tab hoặc chuyển ô, `R` chia đều, `P` đổi kiểu
chia, `L` khoá màn hình, `Shift+L` khoá rồi tắt màn hình, `Ctrl+=`/`Ctrl+-`/`Ctrl+0` đổi tỉ lệ, `Shift+E` thoát. `Alt+Tab` (phím
chính là Alt hay Super đều được) chọn cửa sổ dùng gần nhất trên desktop đang xem.

Kiểm tra biên dịch cho Linux ngay trên Mac:

```sh
rustup target add aarch64-unknown-linux-gnu
cargo check -p compositor -p bar -p lock --target aarch64-unknown-linux-gnu
cargo run -p bar -- --preview target/bar.png --scale 1.5    # xem bar trông thế nào, không cần Linux
cargo run -p bar -- --preview-panel target/panel.png --page tray --scale 2   # trung tâm điều khiển
cargo run -p lock -- --preview target/lock.png --state wrong # xem màn khoá
cargo run -p compositor -- --preview-titlebar target/title.png 2   # xem thanh tiêu đề Desktop 3
```

Các mốc tiếp theo:

1. ~~Thanh bar thật (layer-shell)~~ và ~~kênh IPC compositor ↔ bar~~: đã làm.
2. ~~Kéo khe chỉnh tỉ lệ, popup grab, xdg-decoration~~: đã làm.
3. ~~Chạy thẳng trên phần cứng, gõ tiếng Việt, app X11, đóng gói~~: đã làm (chưa thử trên máy thật).
4. ~~HiDPI, khoá màn hình~~: đã làm (chưa thử trên máy thật).
5. ~~Desktop 3 (cửa sổ tự do): kéo thả, thanh tiêu đề do compositor vẽ, xếp nửa / một phần tư
   màn hình, mép dính, đặt chỗ thông minh~~: đã làm (chưa thử trên máy thật).
6. **Sau đó**: khoá trước khi máy ngủ (logind), chia sẻ màn hình (portal), desktop trên nhiều
   màn hình.

## Chạy

```sh
cargo test --workspace              # chạy toàn bộ test
cargo run -p bar -- --preview bar.png --scale 2            # ảnh xem trước thanh bar (cả trên macOS)
cargo run -p bar -- --preview-panel bang.png --page wifi   # trung tâm điều khiển
cargo run -p lock -- --preview khoa.png --state wrong      # màn khoá
cargo run -p compositor -- --no-bar -c foot                # compositor lồng trong desktop đang chạy
cargo run -p font-lab --release     # xuất ảnh so sánh vào target/font-lab/
cargo run -p font-lab --release -- --font duong/dan/font.ttf   # thêm font khác
```

Chạy thử compositor thật ngay trên Mac (máy ảo Linux, sway không màn hình, bàn phím chuột ảo,
chụp màn hình): xem [tools/README.md](tools/README.md).

## Bộ render chữ

`font-lab` xuất cho mỗi font ba ảnh: nền tối, nền sáng, và một từ phóng to 8 lần để soi từng
điểm ảnh. Mỗi ảnh so sánh 8 kiểu render:

| Kiểu | Hinting | Khử răng cưa | Vị trí | Trộn màu | Làm đậm |
|---|---|---|---|---|---|
| 1. Thô | không | xám | làm tròn | sRGB | không |
| 2. Kiểu Linux mặc định | đầy đủ | xám | làm tròn | sRGB | không |
| 3. Kiểu Windows (ClearType) | đầy đủ | điểm con RGB | làm tròn | sRGB | không |
| 4. Kiểu macOS | không | xám | lẻ 1/4 px | tuyến tính | 0.1 px |
| 5. Kiểu cũ của distro (tới 0.26) | nhẹ | xám | lẻ 1/4 px | tuyến tính | 0.08 px |
| 6. Điểm con RGB, trộn tuyến tính | nhẹ | điểm con RGB | lẻ 1/4 px | tuyến tính | không |
| 7. Như terminal Zed (mặc định) | của font, cho LCD | điểm con RGB | lẻ 1/4 px | DirectWrite | không |
| 8. Như Zed, xám | của font | xám | lẻ 1/4 px | DirectWrite | không |

Xem ảnh ở tỉ lệ 100% (Cmd+0 trong Preview); phóng to thu nhỏ sẽ làm mất khác biệt. Mọi thiết lập
nằm trong `textrender::Settings`, chỉnh rồi chạy lại `font-lab` để so sánh.

**Kiểu mặc định của distro là kiểu 7** (`Settings::RECOMMENDED` = `Settings::ZED_LCD`): thanh bar,
trung tâm điều khiển, menu ứng dụng, màn khoá, màn đăng nhập và thanh tiêu đề do compositor vẽ đều dùng
thiết lập này (qua `ui_kit::fonts`). Mỗi đoạn chữ được vẽ ở độ phân giải thật của màn hình (có tính tỉ
lệ HiDPI), nên điểm con không bị co giãn làm nhoè.

Kiểu 7 làm đúng như terminal của Zed trên Linux (đọc mã nguồn Zed 1.31, `gpui_wgpu`). Zed cũng dựng
nét bằng Skrifa (qua swash) và tô bằng zeno, nên dùng cùng tham số thì ra cùng điểm ảnh:

- Hinting: chỉ dẫn trong font (font không có thì bộ hinting tự động), nhắm màn LCD ngang, giữ nguyên
  khoảng tiến của chữ.
- Điểm con RGB: mỗi kênh R, G, B là độ phủ của nét dịch +0,3 / 0 / −0,3 px. Ảnh mỗi chữ chỉ rộng bằng
  khung nét (như zeno tự tính), nên mép nét trùng lưới điểm ảnh không có viền màu, chữ sắc.
- Vị trí lẻ 1/4 px theo chiều ngang, chiều dọc làm tròn.
- Trộn màu kiểu DirectWrite (chép từ Windows Terminal): trộn trên giá trị sRGB, độ phủ chỉnh theo gamma
  1.8 và độ sáng màu chữ; chữ tối được tăng tương phản 0.5. Chữ sáng trên nền tối nhờ vậy đầy đặn.

`crates/textrender/tests/zed_parity.rs` so với một đoạn ảnh chụp thật terminal Zed trên lapHP: lệch tối
đa 2/255 mỗi kênh (Zed trộn bằng số thực trên GPU), kiểu cũ lệch tới 111/255.

Đổi kiểu khi cần, bằng biến môi trường của phiên: `export` trong `~/.zprofile` (hoặc `~/.profile`; màn
đăng nhập TRE mở phiên qua shell đăng nhập), hoặc đặt trước lệnh `tre` khi chạy lồng:

- `TRE_TEXT_AA=rgb` (mặc định), `bgr` (màn có điểm con xếp B, G, R), `gray` (khử răng cưa xám như Zed,
  hợp màn xoay đứng hay TV tự co giãn hình), `classic` (kiểu 5, kiểu cũ). Chưa đặt thì compositor chọn
  theo thiết lập chữ chung của phiên (đoạn "Chữ của TRE và của mọi app" ở mục Cài lên CachyOS / Arch
  để thử), cùng kiểu với app: KDE tắt điểm con (hay tắt
  khử răng cưa) thì `gray`, KDE chọn BGR thì `bgr`; KDE chưa đặt thì theo màn hình đầu tiên: màn báo
  B, G, R thì `bgr`, điểm con xếp dọc thì `gray`.
- `TRE_TEXT_GAMMA` (1.0…2.2, mặc định 1.8) và `TRE_TEXT_CONTRAST` (từ 0, mặc định 0.5 với điểm con, 1.0
  với xám): như `ZED_FONTS_GAMMA`, `ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST` của Zed.

Chọn font theo thứ tự:

1. Font chung đã chọn trong KDE: dòng `font=` nhóm `[General]` của `kdeglobals`. File font tìm bằng
   `fc-match` như app Qt, GTK. Chữ thường đúng độ đậm đã chọn (Medium thì 500), chữ đậm 700. Cỡ chữ vẫn
   theo thiết kế của từng giao diện. Đổi font trong KDE thì màn khoá nhận ngay lần khoá sau, thanh bar
   và thanh tiêu đề nhận ở lần vào phiên sau. Kết quả `fc-match` được nhớ trong `~/.cache/tre/fonts`
   (lúc vừa vào phiên, đĩa còn nguội, một lần `fc-match` mất hơn một giây trên ổ cứng quay); cài / gỡ
   font hay đổi luật trong `~/.config/fontconfig` thì thời điểm sửa của bộ đệm, cấu hình fontconfig đổi
   và các font được tìm lại. Chép tay font thẳng vào `~/.local/share/fonts` (hoặc `~/.fonts`) cũng vậy;
   chép vào thư mục con trong đó thì chạy `fc-cache` (hoặc xoá `~/.cache/tre/fonts`).
2. Chưa chọn (hoặc máy không có font đó): Google Sans, đậm hơn một chút (`UI_WEIGHT_BOOST`).
3. Không có Google Sans: RobotoMono Nerd Font Propo, không có nữa thì một font đơn cách thường gặp.

Biểu tượng (Wi-Fi, loa, pin, nút nguồn, nút thanh tiêu đề…) là ký tự của font Lucide, vẽ như chữ bằng
cùng bộ render, làm font dự phòng sau font chữ (`textrender::IconFonts`). Mỗi biểu tượng Lucide là một ô
vuông một cỡ chữ đặt trên đường chân chữ, nên được hạ xuống cho tâm ô trùng tâm dòng chữ
(`Renderer::with_icon_font`). Ký tự vùng dùng riêng (U+E000…U+F8FF) lấy từ font biểu tượng trước font
chữ, vì có font chữ cũng gán hình cho vùng này. Biểu tượng dùng đặt tên trong `ui_kit::lucide`, mã ký tự
theo `font/codepoints.json` của gói npm `lucide-static` cùng phiên bản với font trong `PKGBUILD`; thêm
biểu tượng mới thì tra tên ở <https://lucide.dev/icons/> rồi lấy mã trong file đó. Biểu tượng Lucide
không có thì vẫn lấy được từ RobotoMono Nerd Font Propo (font dự phòng sau Lucide).

## Luật chia ở Desktop 2 (kiểu thông minh)

1. Chia đôi ô đang chọn theo cạnh dài hơn: ô ngang thì cửa sổ mới vào bên phải, ô đứng thì vào bên dưới.
2. Ô đang chọn quá nhỏ (ô mới dưới 300×200) thì chia ô lớn nhất.
3. Không còn ô nào đủ lớn thì cửa sổ mới thành tab trong ô đang chọn.
4. Đóng cửa sổ thì ô bên cạnh nở ra lấp chỗ, tỉ lệ đã kéo ở các ô khác giữ nguyên.
5. `Super+mũi tên` sang ô sát cạnh theo hướng đó (có cạnh chung với ô đang chọn), như i3/sway.
   Nhiều ô cùng sát cạnh (ô rộng nằm trên hai ô hẹp) thì về ô vừa ở gần đây nhất (lên rồi xuống là về
   đúng chỗ cũ), chưa ở ô nào thì lấy ô nằm giữa. Cửa sổ thành tab trong một ô: chọn bằng `Alt+Tab`
   hay tab trên thanh bar.
6. `Super+Shift+mũi tên` đổi chỗ với đúng ô mà `Super+mũi tên` sẽ tới; cửa sổ đổi ô, cỡ các ô giữ
   nguyên.

## Việc tiếp theo

1. **Compositor tự viết**: xem các mốc ở mục Compositor phía trên.
2. **Thanh bar**: thông báo (notification).
3. **Cho app GTK/Qt khớp kiểu chữ.** Giao diện của distro đã dùng kiểu 7 (như Zed); app ngoài đã cùng
   kiểu khử răng cưa và cùng độ đậm (thiết lập chữ chung, FreeType làm dày nét), nhưng vẫn nắn nét và
   trộn màu theo cách của FreeType, Qt.
4. **Đóng gói**: repo pacman riêng, ISO dựa trên CachyOS.

## Ghi chú

- Font: giao diện dùng font chung của KDE (hoặc Google Sans), `lucide.ttf` và "RobotoMono Nerd Font
  Propo" trong font hệ thống. Máy chưa có `lucide.ttf` thì chữ vẫn hiện, nhưng biểu tượng sẽ không hiện.
  Thử font chưa cài: đặt `TRE_FONT_DIR` tới thư mục chứa font.
- Giấy phép: GPL-3.0-or-later (`LICENSE`). Font Google Sans (OFL 1.1) và Lucide (ISC) cài kèm giữ giấy phép
  riêng, chép vào /usr/share/licenses/tre-desktop/.
