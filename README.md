# Remo Frost

ブラウザで接続先 PC の実機画面を操作するリモートデスクトップです。
接続先(見られる側)に **Remo Host** を入れると、閲覧側はブラウザだけで使えます。

## いまできること(v0.1.0)

| 項目 | 状態 |
|---|---|
| 接続先 | Linux(X11)+ x11vnc(実機画面 :0) |
| ログイン | 接続先 PC のログインアカウント(PAM で照合) |
| 画面・マウス・キーボード | ○ |
| 複数モニター | ○ アプリ内タブ(メイン画面 / サブ画面 / すべて) |
| 全画面 | ○(iPhone はホーム画面に追加して全画面) |
| スマホ操作 | ○ 直接タップ / トラックパッド、特殊キー(Ctrl・Alt・Win・Esc・F1〜F12・Ctrl+Alt+Del など)、キーボード |
| コピペ | △ 英数字のみ(日本語は次の版) |
| 名前で接続 | ○ PC名.local / 別名.local / IP |
| 接続用アドレスと QR コードの表示 | ○ `remo-host status` |
| 証明書(自前の認証局) | ○ 自動作成、IP が変わったら自動で発行し直し |
| 音声・日本語コピペ・ファイル転送 | 今後対応 |
| RDP(FreeRDP shadow / xrdp) | 今後対応 |
| Windows / Mac 版 Remo Host | 今後対応 |

## 配布物

GitHub Actions(`.github/workflows/build.yml`)で、Linux 用の実行ファイルを作ります。

- `remo-host-v<版>-linux-x86_64` … x86_64 用
- `remo-host-v<版>-linux-arm64` … arm64(Raspberry Pi など)用

どちらも glibc 2.28 以降(Debian 10 / Ubuntu 20.04 / Raspberry Pi OS buster 以降)で動きます。Web アプリは Remo Host に埋め込まれています。

## 接続先(Linux)での導入

1. x11vnc を同じ PC 内だけで待ち受けるように起動しておきます(ログインの関門は Remo Host が受け持ちます)

   ```
   x11vnc -display :0 -localhost -nopw -forever -shared
   ```

   すでに x11vnc がパスワード付きで動いている場合は、そのままでも使えます(接続時にパスワードを聞かれます)。

2. Remo Host を常駐サービスとして登録します

   ```
   chmod +x remo-host-v0.1.0-linux-x86_64
   sudo ./remo-host-v0.1.0-linux-x86_64 install
   ```

   `/usr/local/bin/remo-host` に置かれ、systemd に登録されて起動します。最後に接続用アドレスと QR コードが表示されます。

3. 分かりやすい別名を付ける場合(任意)

   ```
   sudo remo-host set-name remo
   ```

   `https://remo.local:8443` で開けるようになります。PC名と IP でも引き続き開けます。

## 閲覧側(スマホ・PC)での使い方

1. `remo-host status` に出る QR コードを読み取るか、`http://<IP>:8480` を開きます
2. 画面の手順どおりに証明書を入れます(端末ごとに最初の1回だけ)
3. 「Remo Frost を開く」を押し、接続先 PC のユーザー名とパスワードでログインします
4. スマホは「ホーム画面に追加」しておくと、次からアイコンから全画面で使えます

画面の上端の「つまみ」を押す(PC は画面上端にマウスを寄せる)とツールバーが出ます。

## コマンド

| コマンド | 内容 |
|---|---|
| `remo-host status` | 接続用アドレス(別名・PC名・IP)、いまの IP、画面サーバーの状態、QR コードを表示 |
| `remo-host set-name <名前>` | 別名を付ける(同じ名前の機器が LAN 内にあれば知らせます) |
| `remo-host clear-name` | 別名を消す |
| `remo-host install` / `uninstall` | 常駐サービスの登録 / 解除 |

設定ファイル: `/var/lib/remo-host/config.toml`(ポート、橋渡し先、ログインを許可するアカウントなど)

| 項目 | 初期値 |
|---|---|
| Web アプリ(HTTPS) | 8443 |
| 証明書の導入ページ(HTTP) | 8480 |
| 橋渡し先 VNC | 127.0.0.1:5900 |

## ビルド方法

```
cd web && npm ci && node build.mjs        # Web アプリ → web/dist
cd ../host && cargo build --release       # Remo Host(web/dist を埋め込み)
```

古い Linux でも動くように作る場合は `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.28`(arm64 は `aarch64-unknown-linux-gnu.2.28`)を使います。

## ライセンス

MIT ライセンス(`LICENSE`)。組み込んでいる部品のライセンスは `THIRD_PARTY_NOTICES.md` を見てください。

© compact
