#!/usr/bin/env python3
"""Trình phát nhạc giả qua MPRIS, để thử phím phát nhạc trong máy ảo (không cần âm thanh).

    python3 fake-mpris.py TÊN [Playing|Paused|Stopped] [ẢNH_BÌA_BÀI_1 ẢNH_BÌA_BÀI_2 …]

Giữ tên org.mpris.MediaPlayer2.<tên viết thường> trên bus phiên, có danh sách ba bài, làm theo
Play/Pause/PlayPause/Stop/Next/Previous/Seek, báo PropertiesChanged như trình phát thật, và in mỗi
lệnh nhận được ra stdout. Ảnh bìa mặc định là ảnh PNG tự tạo trong /tmp (file://); có thể thay bằng
địa chỉ khác (http://…) theo thứ tự bài. Cần python3-dbus và python3-gi.
"""

import struct
import sys
import zlib

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

ROOT = "org.mpris.MediaPlayer2"
PLAYER = "org.mpris.MediaPlayer2.Player"
PROPS = "org.freedesktop.DBus.Properties"
SONGS = [("Bài số một", "Ca sĩ A"), ("Bài số hai", "Ca sĩ B"), ("Bài số ba", "Ca sĩ C")]
COLORS = [((0x90, 0x59, 0xC8), (0x47, 0x85, 0xEB)), ((0xF9, 0xA5, 0x5B), (0xE6, 0x4E, 0x42)), ((0x41, 0xC7, 0x7C), (0x47, 0x85, 0xEB))]


def write_png(path, size, c0, c1):
    """Ảnh PNG dải màu chéo từ c0 sang c1 (không cần thư viện ảnh)."""
    rows = []
    for y in range(size):
        row = bytearray([0])
        for x in range(size):
            t = (x + y) / (2 * size)
            row += bytes(round(a * (1 - t) + b * t) for a, b in zip(c0, c1))
        rows.append(bytes(row))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(b"".join(rows))) + chunk(b"IEND", b""))


class Player(dbus.service.Object):
    def __init__(self, bus, name, status, arts):
        self.name, self.status, self.song = name, status, 0
        self.arts = []
        for i, (c0, c1) in enumerate(COLORS):
            if i < len(arts):
                self.arts.append(arts[i])
            else:
                path = f"/tmp/fake-mpris-{name.lower()}-{i}.png"
                write_png(path, 128, c0, c1)
                self.arts.append("file://" + path)
        self.bus_name = dbus.service.BusName(f"{ROOT}.{name.lower()}", bus)
        super().__init__(self.bus_name, "/org/mpris/MediaPlayer2")

    def log(self, text):
        print(f"{self.name}: {text}", flush=True)

    def metadata(self):
        title, artist = SONGS[self.song]
        return dbus.Dictionary(
            {
                "mpris:trackid": dbus.ObjectPath(f"/fake/track/{self.song}"),
                "xesam:title": title,
                "xesam:artist": dbus.Array([artist], signature="s"),
                "mpris:artUrl": self.arts[self.song],
            },
            signature="sv",
        )

    def changed(self, **props):
        self.PropertiesChanged(PLAYER, dbus.Dictionary(props, signature="sv"), dbus.Array([], signature="s"))

    def set_status(self, status):
        self.status = status
        self.changed(PlaybackStatus=status)

    def skip(self, step):
        self.song = (self.song + step) % len(SONGS)
        self.changed(Metadata=self.metadata())

    @dbus.service.method(PROPS, in_signature="ss", out_signature="v")
    def Get(self, iface, prop):
        return self.GetAll(iface)[prop]

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, iface):
        if iface == ROOT:
            return {"Identity": self.name, "CanQuit": False, "CanRaise": False, "HasTrackList": False}
        if iface == PLAYER:
            return {
                "PlaybackStatus": self.status,
                "Metadata": self.metadata(),
                "CanPlay": True,
                "CanPause": True,
                "CanGoNext": True,
                "CanGoPrevious": True,
                "CanSeek": True,
                "CanControl": True,
            }
        return {}

    @dbus.service.method(PROPS, in_signature="ssv")
    def Set(self, iface, prop, value):
        pass

    @dbus.service.signal(PROPS, signature="sa{sv}as")
    def PropertiesChanged(self, iface, changed, invalidated):
        pass

    @dbus.service.method(PLAYER)
    def Play(self):
        self.log("Play")
        self.set_status("Playing")

    @dbus.service.method(PLAYER)
    def Pause(self):
        self.log("Pause")
        self.set_status("Paused")

    @dbus.service.method(PLAYER)
    def PlayPause(self):
        self.log("PlayPause")
        self.set_status("Paused" if self.status == "Playing" else "Playing")

    @dbus.service.method(PLAYER)
    def Stop(self):
        self.log("Stop")
        self.set_status("Stopped")

    @dbus.service.method(PLAYER)
    def Next(self):
        self.log("Next")
        self.skip(1)

    @dbus.service.method(PLAYER)
    def Previous(self):
        self.log("Previous")
        self.skip(-1)

    @dbus.service.method(PLAYER, in_signature="x")
    def Seek(self, offset):
        self.log(f"Seek {offset}")


if __name__ == "__main__":
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    name = sys.argv[1] if len(sys.argv) > 1 else "Fake"
    status = sys.argv[2] if len(sys.argv) > 2 else "Paused"
    player = Player(dbus.SessionBus(), name, status, sys.argv[3:])
    player.log(f"sẵn sàng ({status})")
    GLib.MainLoop().run()
