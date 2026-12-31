# サーバータブと疎通確認

[← ドキュメント一覧](README.md)

## サーバータブ (起動・停止・コンソール)

サーバーを子プロセスとして起動し、出力をコンソールに流し、コマンドを送れます。

| キー / コマンド | 動作 |
| --- | --- |
| `S` / `:start` | 起動。EULA が未同意なら先に同意の確認 (`y/n`)。すでに起動しているようなら (ポート応答 / session.lock) 起動しません |
| `X` | 停止 (`サーバーを停止しますか? (y/n)`)。`:stop` は確認なしで同じ動作 |
| `:kill` | 強制終了 (`強制終了します。ワールドが破損する可能性があります。よろしいですか? (y/n)`) |
| `:restart` | 停止し、**正常終了 (終了コード 0)** したら起動 (異常終了なら再起動しません) |
| `:startcmd` | 起動コマンドと、その決まり方 (設定ファイル / 自動判定) を表示 |
| `U` / `:upload` | コンソールの内容を mclo.gs にアップロード (確認あり。[詳細](tabs.md#mclogs-へのアップロード)) |
| `i` | コマンド入力 (vim の insert)。`Enter` で送信 (入力モードは続く)、`Esc` で戻る、`↑` `↓` で履歴 (起動中のみ。履歴は今回のセッション内) |
| `j` `k` `gg` `G` `Ctrl-d` `Ctrl-u` | 移動。`G` は末尾へ移動して追従を再開 (上へ動くと追従停止) |
| `w` / `:set wrap` `:set nowrap` | 長い行の折り返しを切り替え (既定は折り返す。ログタブと同じく `Ctrl-e` / `Ctrl-y` で行の中も移動) |
| `/` `?` `n` `N` / `zh` `zl` / `:clear` | 検索 / 横スクロール (折り返さないとき) / 画面を消す |

- **起動コマンド**: サーバーフォルダの `mcsrv-tui.toml` (任意) で指定できます。
  ```toml
  start_command = ["java", "-Xmx4G", "-jar", "server.jar", "nogui"]   # 文字列でも可 ("java -jar server.jar nogui")
  java = "/usr/lib/jvm/java-21/bin/java"   # start_command が無いときの java。無ければ $JAVA_HOME/bin/java → PATH の java
  jvm_args = ["-Xmx4G"]                    # 自動判定の jar 起動のとき java の後ろに付く
  stop_timeout_secs = 60                   # 既定 60
  stop_command = "stop"                    # 既定 stop
  ```
  無い場合は自動判定します: Forge / NeoForge で `run.sh` (Windows は `run.bat`) があれば `nogui` つきで実行、
  それ以外は `java [jvm_args] -jar <サーバー jar> nogui` (Fabric: `fabric-server-launch.jar`、Quilt: `quilt-server-launch.jar`、
  Paper / Purpur / Folia / Spigot: `paper-*.jar` など、Vanilla: `server.jar`)。判定できないときは `start_command` の設定方法を表示します。
  `run.sh` を使う場合、JVM の引数は Forge の `user_jvm_args.txt` で設定してください (`jvm_args` は使われません)。
- 子プロセスは自分のプロセスグループで動くので、このTUIへの Ctrl-c などは届きません。標準出力と標準エラーを合わせて表示し
  (最大 20000 行)、ANSI の色指定を解釈します (それ以外の制御列は除去)。色の無い行はログタブと同じレベル別の色です。
- **停止**: `stop_command` を標準入力へ送り、`stop_timeout_secs` までのカウントダウンを表示します。時間内に終わらなければ
  メッセージで `:kill` を案内します (勝手には kill しません)。強制終了はプロセスグループごとです。
- **終了コード**: 終了時にコードを表示します。0 以外なら、起動してから新しく作られたクラッシュレポートの名前もメッセージに出します。
- **TUI の終了**: 自分で起動したサーバーが動いていると `サーバーが起動中です。停止してから終了しますか? (y/n)` と確認します。
  `y` で停止 (カウントダウン) を待ってから終了、`n` で終了を取りやめます。`Ctrl-c` は `:q` と同じです。
  `:q!` では確認せず、終了前に stop を送って `stop_timeout_secs` だけ待ち、それでも残れば強制終了します (孤児プロセスは残しません)。
- **別のプロセスで動いているサーバー (RCON)**: サーバーが起動中 (推定) でこのTUIの子ではないとき、`server.properties` が
  `enable-rcon=true` かつ `rcon.password` あり (ポートは `rcon.port`、既定 25575) なら、コンソールは `logs/latest.log` の追従表示になり、
  `i` で入力したコマンドは `127.0.0.1` の RCON (Source RCON プロトコル。複数パケットの応答にも対応) で送られ、応答が `[RCON] …` として
  コンソールに出ます。RCON が無ければ読み取り専用 (ログの追従のみ) で、`server.properties` の設定方法を案内します。
  RCON のパスワードは画面にもログにも出しません (接続のたびにログインするだけで、保持・保存もしません)。
  コマンドの送り先はタブの上部に `送信先: 標準入力 / RCON / なし` と表示します。
- 概要タブの起動状態は、自分で起動したときは `起動中 (このTUIから起動, PID n, 稼働 hh:mm:ss)` と確実な表示になります。
  `java -version` を (起動時に 1 回) 実行して Java のバージョンを概要とコンソールに表示し、MC のバージョンに対して古ければ警告します
  (MC 1.20.5 以降と 26.x は Java 21 以上、1.18〜1.20.4 は 17 以上、1.17 は 16 以上、それ以前は 8 以上)。

### コマンドの予測変換

`i` で入力中に、入力欄のすぐ上へ候補 (最大 8 件) と、いまのコマンドの使い方 (入力中の引数を強調) を出します。

| キー | 動作 |
| --- | --- |
| `Tab` / `Ctrl-n` | 次の候補 (いまの語を置き換える) |
| `Shift-Tab` / `Ctrl-p` | 前の候補 |
| 空白などの文字 | 選んでいる候補を確定して入力を続ける |
| `Enter` | **入力欄の文字列をそのまま送る** (選んでいない候補は入りません) |
| `↑` `↓` | 履歴 |

- 候補は、バニラの主なコマンドと引数、プレイヤー名 (参加中の人が先。ほかに usercache / whitelist / ops、`@a` などのセレクタ)、
  サーバー jar と `mods/*.jar` の `lang/en_us.json` から読んだアイテム・ブロック・エンティティ・効果・エンチャント・バイオームの ID です。
  サーバー jar が見つからないときは ID の候補は出ません。
- MOD やプラグインのコマンドは、`help` の出力がコンソールか RCON の応答に出たときに覚えます。
  別プロセスのサーバーを RCON で操作する場合は、最初の入力時に `help` を 1 回だけ黙って送ります。
  標準入力や FIFO には自動では何も送りません。
- 前方一致を優先し、次に `_` のあとの語 (`sword` で `diamond_sword`)、部分一致です。このセッションで使ったコマンドは先に出ます。
- 消したいときは `init.lua` に `mcsrv.set_option("completion", false)` と書きます。

## 外部からの疎通確認 (`:ping`)

インターネット側から接続できるかを、公開 API (既定: [mcstatus.io](https://mcstatus.io)) に調べてもらいます。
概要タブの `P` か、どのタブからでも `:ping [アドレス[:ポート]]`。**自動では実行しません** (押したときだけ)。

```toml
public_address = "mc.example.com"        # または "mc.example.com:25566"
status_api     = "mcstatus"              # "mcstatus" (既定) か "mcsrvstat" (mcsrvstat.us v3)
# status_api_base = "https://..."        # API の基準 URL を変える (テスト・ミラー用)
# ip_api = "https://api.ipify.org"       # 公開 IP の問い合わせ先
```

- **アドレスの決め方**: `:ping <addr>` > `public_address` > 自動 (`https://api.ipify.org` で公開 IP を調べ、`server.properties` の `server-port` を付ける)。
  自動判定は CGNAT や VPN の内側だと実際と違うので、結果に「自動判定」と出し、`public_address` に固定するよう案内します。
  Lua からは `mcsrv.set_option("mcstatus_api" | "mcsrvstat_api" | "ip_api", url)` でも基準 URL を変えられます (toml が優先)。
- **ローカルの確認**: 同時に `127.0.0.1` (`server-ip` があればそれ) の `server-port` へ Minecraft の Server List Ping (ハンドシェイク + ステータス) を行い、
  バージョン・人数・往復時間を表示して外部の結果と比べます。
- **表示**: 概要タブの「疎通確認」セクションとメッセージ行に、外部から接続可 / 不可、アドレスと解決された IP、バージョン、人数、MOTD、
  API の取得時刻とキャッシュの期限 (どちらの API も約 1 分キャッシュします)、確認時刻、ローカルの結果を出します。
- **原因のヒント**: 外部から不可でローカルが可なら、ポート開放 (ルーター)、ファイアウォール (`ufw allow 25565/tcp`、`firewall-cmd --permanent --add-port=25565/tcp`)、
  `server-ip` が `127.0.0.1` に限られていないか、CGNAT (公開 IP がルーターの WAN IP と違う)、SRV レコードのポート違いを案内します。
  ローカルも不可なら、サーバーが起動していないかポート違いです。
- `--offline` では実行しません (メッセージで断ります)。
- **プライバシー**: 確認のたびに、調べるアドレス (公開 IP またはホスト名とポート) が選んだ外部サービス (mcstatus.io / mcsrvstat.us) に送られます。
  自動判定のときは公開 IP を調べるために api.ipify.org にも接続します。ほかには何も送りません。
