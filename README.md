# Remo Frost

ブラウザで接続先 PC の実機画面を操作するリモートデスクトップです。
接続先(見られる側)に **Remo Frost(Host)** を入れると、閲覧側はブラウザだけで使えます。

## いまできること

機能はここで一旦固定しています。「未検証」のものは、実装していますが十分には検証していないため、動作は保証しません。

| 項目 | 内容 |
|---|---|
| 見られる側 | Windows 10 / 11(Home / Pro)、Linux(X11。x11vnc・xrdp・FreeRDP shadow)、Mac、Android 10 以降(アプリ) |
| 見る側 | Windows / Android / Mac / iPhone のブラウザ(何も入れなくてよい) |
| ログイン | 接続先のログインアカウント(Windows はローカルアカウント / Microsoft アカウント、Linux は PAM、Mac は OS の認証)。独自のパスワード(ログイン名 remo)も設定可。Android は独自のパスワードのみ |
| 画面・マウス・キーボード | 日本語入力も可。スマホは直接タップ / トラックパッド、特殊キー、拡大表示 |
| 複数モニター | アプリ内タブ(メイン画面 / サブ画面 / すべて) |
| コピペ | 日本語も可。Linux は xclip か xsel が必要(1 行コマンドで一緒に入ります) |
| 音声 | 接続先の音をブラウザで再生。メニューの「音声」で入/切 |
| ファイル転送 | 見る側から接続先へ送る(進み具合・速さ・取り消し)、接続先の保存フォルダから取り出す。保存先は既定で「ダウンロード/Remo」、1 ファイル 2 GB まで(どちらも画面から変更可) |
| RDP 接続(Linux) | xrdp(別のデスクトップ)・FreeRDP shadow(いまの画面)に、ログインしたアカウントでつなぐ。VNC と両方あるときは「情報」で切り替え |
| 名前で接続 | PC名.local / 別名.local / IP。http で開いても https に切り替わる |
| 新しい版のお知らせ | Windows はタスクトレイのメニューから更新、Linux・Mac は「情報」に更新コマンドを表示 |

### 確認の状況

| 見られる側 | 確認済み | 未検証(動作は保証しません) | 未対応 |
|---|---|---|---|
| Windows | 画面・操作、コピペ、音声、ファイル転送、タスクトレイ(自動開始・停止)、新しい版への更新、http → https | 複数モニター | ログオン画面・ロック画面・管理者確認の画面を映す |
| Android(アプリ) | 画面・タップ・スワイプ、日本語入力、コピペ、音声、ファイル転送、画面の回転、戻る・ホームなどのキー、画面を消さない設定 | 長時間の使用(電池・止まらないか)、画面ロック中の接続 | 画面ロックの解除、電源を入れた直後の自動開始(Android の制限) |
| Linux(x11vnc) | 画面・操作 | 日本語のコピペ(v0.6.5 で修正)、音声、ファイル転送 | — |
| Linux(xrdp・FreeRDP shadow) | — | 画面・操作・ファイル転送(実機では未確認) | xrdp の別デスクトップでのコピペ・音声 |
| Mac | インストール、画面・操作 | 日本語のコピペ、ファイル転送 | 音声 |

| 見る側 | 確認済み | 未検証(動作は保証しません) |
|---|---|---|
| Android のブラウザ | すべて | — |
| Windows のブラウザ | すべて | — |
| iPhone の Safari | — | 証明書の導入、ホーム画面に追加しての全画面、音声 |

## 配布物

「Releases」に次のファイルを置いています(`release` ブランチにプッシュすると、その版が自動で公開されます)。Web アプリは Remo Frost(Host) に埋め込まれています。

- `remo-host-v<版>-windows-x64.zip` … Windows 10 / 11 用(中の exe をダブルクリック)
- `remo-host-v<版>-windows-x64.exe` … Windows 用の exe そのもの(タスクトレイからの更新で使います)
- `remo-host-v<版>-macos-universal` … Mac 用(1 行コマンドで入れます)
- `remo-host_<版>_amd64.deb` / `remo-host_<版>_arm64.deb` … Ubuntu / Debian / Raspberry Pi OS 用
- `install.sh` / `uninstall.sh` … Linux / Mac 用の 1 行コマンドで使うスクリプト
- `remo-host-v<版>-linux-x86_64` … Linux x86_64 用
- `remo-host-v<版>-linux-arm64` … Linux arm64(Raspberry Pi など)用

Android 版のアプリ(`remo-frost-v<版>.apk`)は GitHub には置かず、Frost Apps のサイト(rider.tokyo)で配布します。GitHub の自動ビルドは未署名の APK を暗号化して `android-build` ブランチに置くだけで、署名は手元で `android/tools/fetch_and_sign.sh` を使って行います(署名鍵は公開していません)。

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

## Android を見られる側にする(アプリ)

1. `remo-frost-v<版>.apk` を入れて Remo Frost を開きます(Android 10 以降、root 不要)
2. 「ログイン用のパスワード」を決めます(6 文字以上。ログイン名は remo)
3. 「必要な許可」をオンにします(ユーザー補助・通知・録音・電池の最適化から外す)。ユーザー補助がオフだと見るだけになります
4. 「開始」を押し、画面共有の確認で「開始」を選びます
5. 別の端末のブラウザで、アプリに出ているアドレスを開きます

右クリックは「戻る」、ホイールはスクロールです。特殊キーのバーに「戻る」「ホーム」「履歴」「通知」が出ます。「見られている間は画面を消さない」設定があります(最初からオン)。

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
