# THIRD_PARTY_NOTICES(第三者の部品とライセンス)

Remo Frost(Remo Frost Web と Remo Host)本体は MIT ライセンスです(`LICENSE`)。
組み込んでいる部品、別途導入して使うものは、それぞれ次のライセンスに従います。

## 組み込んでいるもの

| 部品 | 使いみち | ライセンス | ソース |
|---|---|---|---|
| noVNC 1.7.0 | Web アプリの VNC 接続部分(改変なし) | MPL-2.0(主要部) | https://github.com/novnc/noVNC |
| Rust のライブラリ(tokio、axum、axum-server、rustls、rcgen、mdns-sd、qrcode ほか) | Remo Host | MIT または Apache-2.0 など | 一覧は `host/Cargo.lock`、各ライブラリのライセンスは crates.io を参照 |

noVNC のライセンス文は、Web アプリと一緒に `noVNC-LICENSE.txt` として配信しています。

## 別途導入して使うもの(同梱しない)

| 部品 | 使いみち | ライセンス |
|---|---|---|
| x11vnc | Linux の実機画面(:0)を VNC で出す | GPL-2.0 |
| FreeRDP(shadow サーバー) | Linux の実機画面を RDP で出す(次の版で対応) | Apache-2.0 |
| xrdp | Linux の別セッションを RDP で出す(次の版で対応) | Apache-2.0 |

## 設計の参考にしたもの(コードは流用していません)

| 名前 | ライセンス |
|---|---|
| Remmina(https://github.com/freerdp/remmina) | GPL-2.0 以降 |
| xrdp(https://github.com/neutrinolabs/xrdp) | Apache-2.0 |
