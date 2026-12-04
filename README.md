# Remo Frost

ブラウザで接続先 PC の実機画面を操作するリモートデスクトップです。
接続先(見られる側)に **Remo Frost(Host)** を入れると、閲覧側はブラウザだけで使えます。

## いまできること

| 項目 | 状態 |
|---|---|
| 接続先 | Windows 10 / 11(Home / Pro。画面サーバーは Remo Frost(Host) に内蔵)、Linux(X11)+ x11vnc(実機画面 :0) |
| ログイン | 接続先 PC のログインアカウント(Windows はローカルアカウント / Microsoft アカウント、Linux は PAM)。Remo Frost(Host) 独自のパスワードも設定可 |
| 画面・マウス・キーボード | ○ |
| 複数モニター | ○ アプリ内タブ(メイン画面 / サブ画面 / すべて) |
| 全画面 | ○(iPhone はホーム画面に追加して全画面) |
| スマホ操作 | ○ 直接タップ / トラックパッド、特殊キー(Ctrl・Alt・Win・Esc・F1〜F12・Ctrl+Alt+Del など)、キーボード |
| コピペ | 日本語も可(Windows・Linux・Mac)。Linux は xclip か xsel が必要 |
| 音声 | 接続先の音をブラウザで再生(Windows・Linux。Linux は PipeWire / PulseAudio)。メニューの「音声」で入/切 |
| 名前で接続 | ○ PC名.local / 別名.local / IP |
| 接続用アドレスと QR コードの表示 | ○ `remo-host status` |
| 証明書(自前の認証局) | ○ 自動作成、IP が変わったら自動で発行し直し |
| ファイル転送 | 見る側から接続先へ送る(進み具合・速さ・取り消し)、接続先の保存フォルダから取り出す。保存先は既定で「ダウンロード/Remo」、1ファイル 2 GB まで(どちらも画面から変更可) |
| RDP 接続(Linux) | xrdp(別のデスクトップ)・FreeRDP shadow(いまの画面)に、ログインしたアカウントでつなぐ。VNC と両方あるときは「情報」で切り替え。RDP の別セッションではコピペ・音声は今後対応 |
| Mac 版 Remo Frost(Host) | 試験中(画面・操作・日本語コピペ。音声は今後対応) |

## 配布物

「Releases」に次のファイルを置いています(`release` ブランチにプッシュすると、その版が自動で公開されます)。Web アプリは Remo Frost(Host) に埋め込まれています。

- `remo-host-v<版>-windows-x64.zip` … Windows 10 / 11 用(中の exe をダブルクリック)
- `remo-host-v<版>-macos-universal` … Mac 用(1 行コマンドで入れます)
- `remo-host_<版>_amd64.deb` / `remo-host_<版>_arm64.deb` … Ubuntu / Debian / Raspberry Pi OS 用
- `install.sh` / `uninstall.sh` … Linux / Mac 用の 1 行コマンドで使うスクリプト
- `remo-host-v<版>-linux-x86_64` … Linux x86_64 用
- `remo-host-v<版>-linux-arm64` … Linux arm64(Raspberry Pi など)用

Linux 版は glibc 2.28 以降(Debian 10 / Ubuntu 20.04 / Raspberry Pi OS buster 以降)で動きます。

## 接続先(Windows)での導入

1. `remo-host-v<版>-windows-x64.zip` を展開し、中の exe をダブルクリックし、「インストールしますか?」で「はい」を選びます
   - 「Windows によって PC が保護されました」と出たら「詳細情報」→「実行」を選びます
2. 管理者の確認で「はい」を選ぶと、Program Files に置かれ、ログオン時に自動で起動するよう登録されます
3. ブラウザに接続用のアドレス(別名・PC名・IP)と QR コードが表示されます。あとで見るときはスタートメニューの「Remo Frost(Host) の接続先」を開きます

PIN や顔認証だけで使っていてパスワードがない場合は、管理者のコマンドプロンプトで次を実行し、ログイン名「remo」と設定したパスワードで入ります。

```
"C:\Program Files\RemoHost\remo-host.exe" set-password
```

タスクトレイの Remo Frost のアイコンを押すと、次のことができます。

- 接続先のアドレスと QR コードを表示
- Windows の起動時に自動で開始する / しない
- タスクトレイにアイコンを表示する / しない(消したあとは、remo-host.exe をダブルクリックすると表示に戻せます)
- 新しい版が出たときは「新しい版に更新する」(1 日 1 回確かめます。押すと、いま入っている場所に新しい版を取ってきて入れ替え、起動し直します)
- Remo Frost を停止
- アンインストール

ログは `C:\ProgramData\RemoHost\remo-host.log` にあります。2 MB を超えると `remo-host.old.log` に回し、1 世代だけ残します。証明書の鍵(remo-ca.key)は、管理者と SYSTEM だけが読めるようにしています。

Windows 版の注意:
- 接続先でだれかがログオンしている間に使えます(ログオン画面・ロック画面・管理者確認の画面は映りません)
- モニターをつながずに使う場合は、HDMI ダミープラグを挿すか、仮想ディスプレイのドライバー(Virtual Display Driver など)を入れてください。モニターがないと、画面が小さくなったり映らなかったりします

## 接続先(Linux / Mac)での導入

ターミナルで次の 1 行を実行します(CPU の種類に合う版が自動で入り、常駐の登録まで済みます)。

```
curl -fsSL https://github.com/compact-git/remo-frost/releases/latest/download/install.sh | sudo sh
```

Ubuntu / Debian / Raspberry Pi OS では、Releases にある `remo-host_<版>_amd64.deb`(Raspberry Pi などは `_arm64.deb`)でも入れられます。

```
sudo apt install ./remo-host_<版>_arm64.deb
```

Linux では、画面を出すサーバー(x11vnc など)を同じ PC 内だけで待ち受けるように起動しておきます(ログインの関門は Remo Frost(Host) が受け持ちます)。

```
x11vnc -display :0 -localhost -nopw -forever -shared
```

Mac では「画面共有」をオンにしてください。場所は macOS のバージョンで違います。

- macOS 13 Ventura 以降:「システム設定」→「一般」→「共有」→「画面共有」
- macOS 12 Monterey 以前(Mojave など):「システム環境設定」→「共有」→「画面共有」

接続するときに Mac のユーザー名とパスワードを聞かれます。

アンインストール:

```
curl -fsSL https://github.com/compact-git/remo-frost/releases/latest/download/uninstall.sh | sudo sh
```

分かりやすい別名を付ける場合(任意): `sudo remo-host set-name remo`

## 閲覧側(スマホ・PC)での使い方

1. `remo-host status` に出る QR コードを読み取るか、`http://<IP>:8480` を開きます
2. 画面の手順どおりに証明書を入れます(端末ごとに最初の1回だけ)
3. 「Remo Frost を開く」を押し、接続先 PC のユーザー名とパスワードでログインします
4. スマホは「ホーム画面に追加」しておくと、次からアイコンから全画面で使えます

画面の上端の「つまみ」を押す(PC は画面上端にマウスを寄せる)とツールバーが出ます。

「.local」の名前(PC名.local や 別名.local)で開くと、ブラウザによっては外部の公開サイトと見なして、警告や確認が何度も出ることがあります。動作に問題はありませんが、気になる場合は IP アドレスで開いてください。

## コマンド

| コマンド | 内容 |
|---|---|
| `remo-host status` | 接続用アドレス(別名・PC名・IP)、いまの IP、画面サーバーの状態、QR コードを表示 |
| `remo-host set-name <名前>` | 別名を付ける(同じ名前の機器が LAN 内にあれば知らせます) |
| `remo-host set-password` / `clear-password` | Remo Frost(Host) 独自のパスワードを設定 / 削除(ログイン名は remo) |
| `remo-host clear-name` | 別名を消す |
| `remo-host install` / `uninstall` | 常駐サービスの登録 / 解除 |

設定ファイル: Linux は `/var/lib/remo-host/config.toml`、Windows は `C:\ProgramData\RemoHost\config.toml`(ポート、橋渡し先、ログインを許可するアカウントなど)

| 項目 | 初期値 |
|---|---|
| Web アプリ(HTTPS) | 8443 |
| 証明書の導入ページ(HTTP) | 8480 |
| 橋渡し先 VNC | Linux は 127.0.0.1:5900、Windows は内蔵サーバー 127.0.0.1:15900 |

## ビルド方法

```
cd web && npm ci && node build.mjs        # Web アプリ → web/dist
cd ../host && cargo build --release       # Remo Frost(Host)(web/dist を埋め込み)
```

古い Linux でも動くように作る場合は `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.28`(arm64 は `aarch64-unknown-linux-gnu.2.28`)を使います。

## ライセンス

MIT ライセンス(`LICENSE`)。組み込んでいる部品のライセンスは `THIRD_PARTY_NOTICES.md` を見てください。

© compact
