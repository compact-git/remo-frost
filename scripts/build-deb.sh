#!/bin/sh
# .deb を作る: build-deb.sh <版> <amd64|arm64> <実行ファイル> <出力フォルダ>
set -eu
V=$1; ARCH=$2; BIN=$3; OUT=$4
ROOT=$(mktemp -d)
chmod 755 "$ROOT"
mkdir -p "$ROOT/DEBIAN" "$ROOT/usr/bin" "$ROOT/lib/systemd/system" "$ROOT/etc/pam.d"
install -m 755 "$BIN" "$ROOT/usr/bin/remo-host"
cat > "$ROOT/lib/systemd/system/remo-host.service" <<UNIT
[Unit]
Description=Remo Frost(Host)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/bin/remo-host run
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
UNIT
cat > "$ROOT/etc/pam.d/remo-host" <<PAM
# Remo Frost(Host) のログイン照合
auth include common-auth
account include common-account
PAM
cat > "$ROOT/DEBIAN/control" <<CTRL
Package: remo-host
Version: $V
Architecture: $ARCH
Maintainer: compact
Section: net
Priority: optional
Depends: libc6 (>= 2.28), libpam0g
Recommends: x11vnc, xclip, pulseaudio-utils | pipewire-bin
Description: Remo Frost Web の接続先に入れる補助プログラム
 ブラウザから、この PC の実機画面を操作できるようにします(同じ LAN 内のみ)。
CTRL
echo "/etc/pam.d/remo-host" > "$ROOT/DEBIAN/conffiles"
cat > "$ROOT/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
mkdir -p /var/lib/remo-host
systemctl daemon-reload || true
systemctl enable --now remo-host || true
sleep 1
/usr/bin/remo-host status || true
POST
cat > "$ROOT/DEBIAN/prerm" <<'PRE'
#!/bin/sh
set -e
systemctl disable --now remo-host || true
PRE
cat > "$ROOT/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
systemctl daemon-reload || true
POSTRM
chmod 755 "$ROOT/DEBIAN/postinst" "$ROOT/DEBIAN/prerm" "$ROOT/DEBIAN/postrm"
mkdir -p "$OUT"
dpkg-deb --root-owner-group --build "$ROOT" "$OUT/remo-host_${V}_${ARCH}.deb"
rm -rf "$ROOT"
