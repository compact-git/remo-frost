#!/bin/sh
# Remo Frost(Host) のアンインストール(Linux / Mac)
#   curl -fsSL https://github.com/compact-git/remo-frost/releases/latest/download/uninstall.sh | sudo sh
set -eu
[ "$(id -u)" = "0" ] || { echo "エラー: コマンドの前に sudo を付けて実行してください" >&2; exit 1; }
if [ -x /usr/local/bin/remo-host ]; then
  /usr/local/bin/remo-host uninstall || true
  rm -f /usr/local/bin/remo-host
fi
if command -v dpkg >/dev/null 2>&1 && dpkg -s remo-host >/dev/null 2>&1; then
  apt-get remove -y remo-host || dpkg -r remo-host
fi
echo "Remo Frost(Host) を削除しました。"
echo "設定と証明書も消す場合は、次を実行してください:"
if [ "$(uname -s)" = "Darwin" ]; then
  echo "  sudo rm -rf \"/Library/Application Support/RemoHost\""
else
  echo "  sudo rm -rf /var/lib/remo-host"
fi
