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

# Linux:日本語のコピペに使う xclip を入れる(入っていなければ)
if [ "$OS" = "Linux" ] && ! command -v xclip >/dev/null 2>&1 && ! command -v xsel >/dev/null 2>&1; then
  say "日本語のコピペに使う xclip を入れています…"
  if command -v apt-get >/dev/null 2>&1; then
    if ! DEBIAN_FRONTEND=noninteractive apt-get install -y -q xclip >/dev/null 2>&1; then
      apt-get update -q >/dev/null 2>&1 || true
      DEBIAN_FRONTEND=noninteractive apt-get install -y -q xclip >/dev/null 2>&1 || true
    fi
  elif command -v dnf >/dev/null 2>&1; then
    dnf install -y -q xclip >/dev/null 2>&1 || true
  elif command -v pacman >/dev/null 2>&1; then
    pacman -S --noconfirm --needed xclip >/dev/null 2>&1 || true
  elif command -v zypper >/dev/null 2>&1; then
    zypper -n -q install xclip >/dev/null 2>&1 || true
  fi
  command -v xclip >/dev/null 2>&1 || say "※ xclip を入れられませんでした。日本語のコピペを使うには、手で xclip を入れてください"
fi

if [ "$OS" = "Darwin" ]; then
  say ""
  say "■ Mac ではあと 1 つ設定が必要です。「画面共有」をオンにしてください"
  say "  macOS 13 Ventura 以降:「システム設定」→「一般」→「共有」→「画面共有」"
  say "  macOS 12 Monterey 以前:「システム環境設定」→「共有」→「画面共有」"
fi
