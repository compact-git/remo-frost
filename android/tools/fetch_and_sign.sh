#!/bin/sh
# android-build ブランチの暗号化された未署名 APK を取り出し、署名して出力する(手元で使う)
#   fetch_and_sign.sh <build-transport.key> <remo-frost-release.p12> <パスワードのファイル> <出力フォルダ>
set -eu
KEY=$1; P12=$2; PWF=$3; OUT=$4
HERE=$(cd "$(dirname "$0")" && pwd)
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
git -C "$HERE/../.." fetch -q -f origin android-build:refs/remotes/origin/android-build
git -C "$HERE/../.." archive origin/android-build | tar -x -C "$TMP"
ENC=$(ls "$TMP"/*-unsigned.apk.enc); NAME=$(basename "$ENC" -unsigned.apk.enc)
openssl pkeyutl -decrypt -inkey "$KEY" -pkeyopt rsa_padding_mode:oaep -in "$TMP/$NAME-unsigned.key.enc" -out "$TMP/k.txt"
openssl enc -d -aes-256-cbc -pbkdf2 -in "$ENC" -out "$TMP/u.apk" -pass file:"$TMP/k.txt"
python3 "$HERE/sign_apk.py" "$TMP/u.apk" "$P12" "$(cat "$PWF")" "$OUT/$NAME.apk"
