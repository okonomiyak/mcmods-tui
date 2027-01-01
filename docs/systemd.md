# systemd で動かすサーバー

[← ドキュメント一覧](README.md)

## systemd で動かすサーバー

サーバーを systemd のユニットで動かしているときも、サーバータブから操作できます。
`mcsrv-tui.toml` にユニットを書くと、`S` / `X` / `:restart` / `:kill` が `systemctl` で実行されます。

```toml
systemd_unit  = "minecraft.service"   # 必須。これを書くと systemd 管理として扱う
systemd_scope = "system"              # "system" (既定) か "user" (systemctl --user)
systemd_sudo  = false                 # true なら `sudo -n systemctl ...` で実行 (パスワードは聞かない)
console       = "log"                 # "log" (既定: logs/latest.log) か "journal" (journalctl -u <unit> -f -n 200 -o cat)
stdin_fifo    = "/run/minecraft/stdin" # 任意。FIFO ならここへコマンドを書く
# systemctl_path = "/usr/bin/systemctl"  # 任意。環境変数 MCSRV_SYSTEMCTL / MCSRV_JOURNALCTL でも指定可
# journalctl_path = "/usr/bin/journalctl"
```

- **動作**: `S` は `systemctl start`、`X` (y/n の確認あり) と `:stop` は `systemctl stop`、`:restart` は `systemctl restart`、
  `:kill` (y/n の確認あり) は `systemctl kill -s SIGKILL` です。バックグラウンドで実行し、`停止中… systemctl stop minecraft.service` のように進行を出し、
  成功または stderr をメッセージに出します。**RCON の `stop` は送りません** (`Restart=always` / `on-failure` だと systemd が再起動してしまうため)。
  `systemctl stop` で止めるので、`Restart=` があっても自動では再起動されません。
- **終了**: TUI を終了しても systemd のサーバーは止めません (確認も出ません)。
- **状態**: 数秒ごとに `systemctl show` (ActiveState / SubState / MainPID / ActiveEnterTimestamp / NRestarts / Result / Restart) を実行し、
  概要タブに `起動中 (systemd: minecraft.service, PID n, 稼働 hh:mm:ss)` や 起動処理中 / 停止処理中 / 失敗 (Result) を表示します。
  サーバータブの上部にもユニット名と状態が出ます。
- **自動検出** (Linux のみ): `systemd_unit` を書いていなくても、サーバーが動いていれば、cwd がサーバーフォルダの (またはサーバーポートを待ち受けている) プロセスの
  `/proc/<pid>/cgroup` からユニットを探します (`system.slice/X.service` または `user@UID.service/.../X.service` → user scope)。
  見つかると概要タブに「自動検出」と出て、`systemd_unit` を書いて固定するよう案内します (固定すると**停止中でも** `S` で起動できます)。
- **権限**: TUI の中でパスワードは聞きません。次のどれかにしてください。
  - サーバー用ユーザーで TUI を起動する: `sudo -u minecraft mcsrv-tui /srv/minecraft` (user scope ならこれが自然です)。
  - `systemd_sudo = true` にして、sudoers で該当する `systemctl` だけパスワードなしを許可する。例 (`visudo -f /etc/sudoers.d/mcsrv-tui`):
    ```
    alice ALL=(root) NOPASSWD: /usr/bin/systemctl --no-ask-password start minecraft.service, \
        /usr/bin/systemctl --no-ask-password stop minecraft.service, \
        /usr/bin/systemctl --no-ask-password restart minecraft.service, \
        /usr/bin/systemctl --no-ask-password kill -s SIGKILL minecraft.service
    ```
    実際に実行されるのは `sudo -n systemctl --no-ask-password start minecraft.service` の形なので、引数もこの形で許可します
    (`alice` は TUI を起動するユーザー、パスは `command -v systemctl` で確認)。状態の取得 (`systemctl show`) は権限が要らないので sudo を通しません。
  - または polkit のルールで、そのユニットの `org.freedesktop.systemd1.manage-units` を許可する。
  「a password is required」のようなエラーのときは、この方法を案内するメッセージを出します。
- **コンソール**: `console = "journal"` なら `journalctl` で追います (user scope は `--user`)。journalctl が使えない (権限がない、`systemd-journal` グループに入っていない等) ときは
  メッセージを出して `logs/latest.log` の追従に戻ります。
- **コマンドの送信** (`i`): `stdin_fifo` が FIFO ならそこへ 1 行ずつ書きます (開くときにブロックしません。読み手がいないときはエラーメッセージ)。
  無ければ RCON (`enable-rcon=true`)。送り先はタブ上部に `送信先: FIFO / RCON / なし` と出ます。
- systemd が無い環境 (macOS / Windows) や `systemd_unit` 未設定では何も変わりません。`systemd_unit` を書いたのに `systemctl` が無いときはエラーを表示します。

ユニットの例:

```ini
# /etc/systemd/system/minecraft.service
[Unit]
Description=Minecraft server
After=network.target

[Service]
User=minecraft
WorkingDirectory=/srv/minecraft
ExecStart=/usr/bin/java -Xmx4G -jar server.jar nogui
Restart=on-failure
# `systemctl stop` は SIGTERM を送り、サーバーはワールドを保存して終了します (終了コード 143 を成功扱いにする)
SuccessExitStatus=143
TimeoutStopSec=90

[Install]
WantedBy=multi-user.target
```

**FIFO でコマンドを送る場合 (任意)**: RCON を使わずに標準入力へ送りたいときは、`.socket` ユニットに FIFO を作らせて
サービスの標準入力に繋ぎます。FIFO は systemd が開いたままにするので、サーバーの再起動中も書き込みがブロックしません。

```ini
# /etc/systemd/system/minecraft.socket
[Unit]
PartOf=minecraft.service

[Socket]
ListenFIFO=/run/minecraft.stdin
SocketUser=minecraft
SocketGroup=minecraft
SocketMode=0660
RemoveOnStop=true
```

`minecraft.service` には次を足します (`StandardInput=socket` にすると出力も既定でソケットへ行くので、出力先を journal に戻します)。

```ini
[Unit]
Requires=minecraft.socket
After=minecraft.socket

[Service]
Sockets=minecraft.socket
StandardInput=socket
StandardOutput=journal
StandardError=journal
```

`mcsrv-tui.toml` には `stdin_fifo = "/run/minecraft.stdin"` と書きます
(TUI を起動するユーザーが `minecraft` グループに入っている必要があります)。上の構成は実機では確認していないので、うまくいかないときは RCON を使ってください。
