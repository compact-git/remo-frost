#!/bin/sh
# Remo Frost(Host) のインストール(Linux / Mac)
#   curl -fsSL https://github.com/compact-git/remo-frost/releases/latest/download/install.sh | sudo sh
set -eu
REPO="compact-git/remo-frost"

say() { printf '%s\n' "$*"; }
die() { printf 'エラー: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" = "0" ] || die "管理者権限が必要です。コマンドの前に sudo を付けて実行してください"
command -v curl >/dev/null 2>&1 || die "curl が見つかりません"

# 最新版の番号を調べる(GitHub の「最新リリース」の転送先から読み取る)
TAG=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" | sed 's#.*/tag/##')
case "$TAG" in v[0-9]*) ;; *) die "最新版を確認できませんでした" ;; esac
V=${TAG#v}

OS=$(uname -s)
ARCH=$(uname -m)
case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64) A=x86_64 ;;
      aarch64|arm64) A=arm64 ;;
      *) die "この CPU($ARCH)にはまだ対応していません(x86_64 と arm64 に対応)" ;;
    esac
    FILE="remo-host-v$V-linux-$A"
    ;;
  Darwin) FILE="remo-host-v$V-macos-universal" ;;
  *) die "この OS($OS)には対応していません" ;;
esac

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
say "Remo Frost(Host) v$V をダウンロードしています…"
curl -fSL --progress-bar -o "$TMP/remo-host" "https://github.com/$REPO/releases/download/$TAG/$FILE" || die "ダウンロードできませんでした($FILE)"
chmod +x "$TMP/remo-host"
"$TMP/remo-host" install

if [ "$OS" = "Darwin" ]; then
  say ""
  say "■ Mac ではあと 1 つ設定が必要です"
  say "  「システム設定」→「一般」→「共有」→「画面共有」をオンにしてください"
fi
