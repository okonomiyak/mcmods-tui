# mcsrv-tui

Minecraft サーバーのディレクトリを管理する、vim 風キーバインドの TUI です (Rust + ratatui)。
`mods` フォルダの管理 (更新確認・有効/無効・削除など) に加えて、サーバーの概要、
`server.properties` の編集、ログの閲覧を 1 つの画面にタブでまとめています。

- **概要**: サーバー種別・バージョン、ワールドのサイズ、EULA、起動状態 (推定)、最新のクラッシュレポート
- **MOD**: `.jar` / `.jar.disabled` の一覧、Modrinth / CurseForge での更新確認、有効/無効の切り替え、更新の適用、削除、アイコン表示
- **設定**: `server.properties` の表形式の編集 (型の検証つき。コメントや順序は保ったまま保存)
- **ログ**: `logs/latest.log` の追従表示、過去ログ (`.log` / `.log.gz`)・クラッシュレポートの閲覧
- **プラグイン** (Paper / Spigot / Purpur / Folia / Bukkit、または `plugins/` がある場合): MOD タブと同じ操作で `plugins/` を管理
- **ワールド**: ワールド一覧 (level.dat の情報・サイズ)、zip バックアップ、復元、データパックの有効/無効
- **プレイヤー**: ホワイトリスト・OP・BAN・IP BAN の閲覧と編集
- **コンフィグ**: `config/` ・ `<ワールド>/serverconfig/` ・ `defaultconfigs/` のファイルを色付きで閲覧 (`e` で外部エディタ)
- **サーバー**: サーバーの起動・停止・再起動とコンソール (このTUIが子プロセスとして起動する)

## インストール

[Rust](https://rustup.rs/) (1.85 以降) が入っていれば、次の 1 行で `mcsrv-tui` コマンドとして使えるようになります
(`~/.cargo/bin` に入ります。rustup で入れた Rust なら PATH は設定済みです)。

```sh
cargo install --git https://github.com/okonomiyak/mcmods-tui --locked
```

手元にクローンしてある場合は、そのフォルダで `cargo install --path . --locked` でも同じです。
更新するときは同じコマンドに `--force` を付けて実行し直します。アンインストールは `cargo uninstall mcsrv-tui` です。

### ビルド済みファイルを使う (Rust 不要)

[Releases](https://github.com/okonomiyak/mcmods-tui/releases) に、Linux 向けのビルド済みファイルを置いています (Windows / macOS では上の `cargo install` を使ってください)。

| ファイル名の末尾 | 環境 |
| --- | --- |
| `x86_64-unknown-linux-musl.tar.gz` | Linux (x86_64)。静的リンクなので、ディストリビューションを問わず動きます |
| `aarch64-unknown-linux-musl.tar.gz` | Linux (ARM64。Raspberry Pi 4/5 の 64bit OS、ARM の VPS など) |

展開して出てくる `mcsrv-tui` を、PATH の通ったフォルダに置けばコマンドとして使えます。

```sh
tar xzf mcsrv-tui-v0.1.0-x86_64-unknown-linux-musl.tar.gz
install -m 755 mcsrv-tui-v0.1.0-x86_64-unknown-linux-musl/mcsrv-tui ~/.local/bin/   # ~/.local/bin が PATH にある場合
```

- 各ファイルには `.sha256` を添えています (`sha256sum -c ファイル名.sha256` で確認できます)。
- リポジトリが非公開の間は、Releases のファイルはリポジトリにアクセスできるアカウントでしか取得できません。
  ブラウザでログインしてダウンロードするか、`gh release download --repo okonomiyak/mcmods-tui --pattern '*linux-musl*'` を使ってください。

インストールせずに試すだけなら、クローンしたフォルダで `cargo run --release -- <サーバーのフォルダ>` でも動きます。

## 実行

```sh
mcsrv-tui [DIR] [--mc-version X] [--loader fabric|quilt|forge|neoforge] [--offline] [--image-protocol auto|halfblocks|sixel|kitty|iterm2|none]
```

| オプション | 説明 |
| --- | --- |
| `DIR` | サーバーのディレクトリ (省略時はカレントディレクトリ)。フォルダでなければ起動前にエラー終了します |
| `--mc-version X` | 更新チェック対象の Minecraft バージョン。省略時はサーバーから検出し、できなければ MOD から推定 |
| `--loader L` | 更新チェック対象のローダー (`fabric` / `quilt` / `forge` / `neoforge`)。省略時は同上 |
| `--offline` | ネットワークを使った更新チェックをしない |
| `--image-protocol P` | プレビュー欄のアイコン表示方式 (`auto` / `halfblocks` / `sixel` / `kitty` / `iterm2` / `none`)。`auto` は起動時に端末へ問い合わせ、判別できなければ halfblocks。`none` は文字情報のみ |
| `--export md\|csv\|json` | TUI を開かずに MOD の一覧を書き出して終了する (`--offline` でなければ更新チェックも行う。サーバーモード・MOD のみモードの両方で動作) |
| `--output PATH` | `--export` の出力先 (省略時は標準出力)。エラーは標準エラーに出力し、終了コードは 0 以外 |
| `--config PATH` | Lua 設定ファイル ([設定 (Lua)](#設定-lua) を参照)。省略時はユーザーの設定フォルダの `mcsrv-tui/init.lua`。サーバーのフォルダからは読みません |
| `--list-actions` | キー割り当てのコンテキストとアクション (既定のキー・説明) を表示して終了 |

### サーバーモードと MOD のみモード

- **サーバーモード**: `DIR` に `server.properties` / `eula.txt` / `mods/` / `plugins/` / サーバーの jar
  (`server.jar`、`paper-*.jar`、`fabric-server-launch.jar` など) のどれかがあると、サーバーのディレクトリとして開き、
  タブ (概要 / MOD / [プラグイン] / 設定 / ログ / ワールド / プレイヤー / コンフィグ / サーバー / Modrinth) を表示します。プラグインタブは Paper 系のサーバー、または `plugins/` がある場合だけ、
  MOD タブは `mods/` がある (または Paper 系でない) 場合だけ表示します (両方あるハイブリッドサーバーでは両方)。MOD 一覧の対象は `DIR/mods` です (無ければ MOD タブに
  「mods フォルダがありません」と表示し、作成後に `r` で読み込めます)。
- **MOD のみモード**: 上の目印が無く、`*.jar` / `*.jar.disabled` が並んでいるフォルダ (= `mods` フォルダそのもの) を指定すると、
  従来どおり MOD 一覧だけを開きます (タブはありません)。

```sh
mcsrv-tui ~/server            # サーバーモード (概要 / MOD / 設定 / ログ)
mcsrv-tui ~/server/mods       # MOD のみモード
```

### MC バージョンとローダーの自動推定

`--mc-version` / `--loader` を指定しない場合は、まずサーバーの構成から検出した値 (概要タブの値) を使い、
検出できなかった項目だけ MOD から推定します。ローダーは jar 内メタデータの多数決、
MC バージョンは Modrinth で識別できた jar の対応バージョンのうち最も多いものを使います
(Modrinth で見つからなければ CurseForge の照合結果から推定)。
推定した場合、右上のタイトルに `MC 1.20.1 / Fabric (自動推定)` のように表示されます。

### CurseForge

Modrinth で見つからなかった jar は CurseForge で照合します。環境変数 `CURSEFORGE_API_KEY` に
API キーを設定してください。未設定の場合、それらは「CFキー未設定」と表示されます。

```sh
CURSEFORGE_API_KEY=xxxxxxxx ./target/release/mcsrv-tui ~/server
```

## タブ

サーバーモードでは画面上部にタブが並びます。各タブはカーソル位置・モードを個別に保ちます
(設定タブの未保存の編集も、ほかのタブへ移っても残ります)。

| キー | 動作 |
| --- | --- |
| `gt` / `Tab` | 次のタブ |
| `gT` / `Shift-Tab` | 前のタブ |
| `{n}gt` | n 番目のタブへ (`3gt` で 3 番目。vim と同じ) |
| `:tab N` / `:tabn` / `:tabp` | N 番目 / 次 / 前のタブ (`:tabfirst` `:tablast` も可) |
| `F1` / `:h` | 表示中のタブのキー一覧 (全タブ共通のキーを含む) |
| `:q` `:q!` `:wq` `:x` `Ctrl-c` | 終了 (どのタブからでも。設定に未保存の編集があると `:q` は拒否) |

数字キーは count (`5j` など) なので、タブの切り替えには使いません。
下部の行の右側には、どのタブでも `gt/Tab:次のタブ` を固定で表示します (狭いときは他のヒントを先に省きます)。
バックアップ実行中に終了すると、バックアップは中止され作りかけのファイルは削除されます。

## 概要タブ

- サーバー種別 (Fabric / Quilt / Forge / NeoForge / Paper / Vanilla) と Minecraft・ローダーのバージョン。
  検出できないものは「不明」と表示します。検出した Minecraft バージョン・ローダーは MOD タブの更新確認にも使われます
  (CLI の指定が優先)。
- ワールド (`server.properties` の `level-name`、既定 `world`) のサイズと最終更新、
  ワールド / `_nether` / `_the_end` / `mods` / `config` / `logs` / `crash-reports` / `mods_backup` のサイズ
  (バックグラウンドで再帰的に計算し、完了までは「計算中…」)。
- MOD の件数 (有効 / 無効) と更新ありの件数 (MOD タブのデータから)。
- EULA の状態。`:eula` → `EULA (https://aka.ms/MinecraftEULA) に同意しますか? (y/n)` → `y` で `eula.txt` に `eula=true` を書きます
  (他の行は保ち、ファイルが無ければ作成)。
- 起動状態 (**推定**): `127.0.0.1:<server-port>` への TCP 接続と、`<ワールド>/session.lock` が他のプロセスにロックされているかで判定します
  (ロックは取得せず問い合わせるだけ)。数秒ごとに自動更新し、`r` で全体を再読込します。
  別ホストで動いているサーバーや、ポートを変えたプロキシ越しの場合は判定できません。
- 最新のクラッシュレポート (`crash-reports/` の最も新しいファイルと日時)。

| キー | 動作 |
| --- | --- |
| `r` | 再読込 (サイズ・起動状態も再計算) |
| `j` `k` `Ctrl-d` `Ctrl-u` `G` | スクロール (画面が狭いとき) |
| `:eula` | EULA に同意 |
| `P` / `:ping [addr]` | 外部からの疎通確認 (公開 API に問い合わせ) |

## 設定タブ (server.properties)

`server.properties` をキーと値の表で表示します。ファイルに無い既知のキーは薄い色で既定値を表示し、
編集すると末尾に追加されます。下の欄に選択中のキーの説明・型・範囲・既定値を表示します。
`*` は未保存の変更、薄い表示は既定値と同じ値です。`rcon.password` は `****` で伏せ、編集中だけ表示します。
未知のキーは文字列として扱います。

| キー | 動作 |
| --- | --- |
| `j` `k` `gg` `G` `Ctrl-d` `Ctrl-u` など | 移動 |
| `Space` | 真偽値を切り替え (選択式は次の候補へ) |
| `Enter` / `c` | 値を編集 (1 行エディタ。`Enter` で確定、`Esc` で取消。型・範囲が不正なら確定されずエラーを表示)。選択式 (`difficulty` など) は候補一覧が開き、`j` `k` `Enter` で選びます |
| `u` / `Ctrl-r` | 編集を元に戻す / やり直す |
| `/` `?` `n` `N` | キー名の検索 |
| `:w` | 保存 (初回は元のファイルを `server.properties.bak` にコピー。ファイルが無ければ作成) |
| `:wq` / `:x` | 保存して終了 |
| `:q` | 未保存の編集があると `E37: 変更が保存されていません (:q! で破棄)` で拒否 |
| `:q!` | 編集を捨てて終了 |
| `:e!` | ディスクから読み直す (編集は破棄) |

保存時、変更していない行 (コメント・空行・並び順・未知のキー・`:` や空白の区切り・エスケープ・継続行) は元のまま書き戻し、
変更した行だけ `key=value` で書き直します。何も変更しなければファイルはバイト単位で同一です。
サーバーが起動中 (推定) のときは、保存後に `サーバー起動中: 再起動するまで反映されません` と表示します。

## 狭い画面

端末が狭くても使えるように、次のように表示を変えます (120 桁以上はふつうの表示です)。

- タブの帯は、選択中のタブが必ず見えます。入らないときは他のタブを番号だけにし、さらに左右に送ります (`‹` `›`)。
- 下の行のヒントは項目単位で後ろから省きます。長いメッセージは `…` で切り、全文は `:messages` で読めます。
- 一覧は、ファイル → 元 → バージョンのように列を落とします。コンフィグは 70 桁未満でツリーかビューアの片方だけを出します
  (`l` / `Enter` で開き、`h` で戻る)。
- 確認の枠が画面に入りきらないときは `j` `k` でスクロールします。
- 30x8 未満では「画面が小さすぎます」とだけ表示します (キー操作は効きます)。

## ログタブ

`logs/latest.log` を開いて末尾を追従します (約 0.5 秒ごとに追記を確認。ファイルが切り詰められたり、
ローテーションで差し替わったりしたら読み直します)。`o` で `logs/*.log` / `logs/*.log.gz` (gzip は自動で展開) /
`crash-reports/*.txt` を新しい順に選べます (サイズ・日時つき)。読み込みは UI を止めないようバックグラウンドで行い、
最新の 100000 行だけを保持します (超えた分は省略し、その旨を枠の下に表示)。

レベルは Vanilla / Fabric (`[12:34:56] [Server thread/INFO]: ...`)、Forge / NeoForge
(`[15Mar2024 12:34:56.789] [main/INFO] [logger/]: ...`)、Paper (`[12:34:56 INFO]: ...`) の形式から判定し、
スタックトレースなどレベルの無い行は直前の行のレベルを引き継ぎます。ERROR / FATAL は赤、WARN は黄、DEBUG / TRACE は暗く表示します。

| キー | 動作 |
| --- | --- |
| `j` `k` `gg` `Ctrl-d` `Ctrl-u` `Ctrl-f` `Ctrl-b` | 移動。上へ動くと追従を止めます (タイトルが `停止中` に) |
| `G` | 末尾へ移動して追従を再開 (タイトルが `追従中` に。`12G` は行番号の指定で、追従は再開しません) |
| `f` | 絞込を切り替え (ALL → WARN以上 → ERROR) |
| `o` | ファイル選択 (`j` `k` `Enter`、`Esc` で閉じる) |
| `/` `?` `n` `N` | 検索 (大文字小文字を区別せず、一致箇所をハイライト) |
| `w` / `:set wrap` `:set nowrap` | 長い行の折り返しを切り替え (既定は折り返す) |
| `Ctrl-e` / `Ctrl-y` | 1 行下 / 上。画面より長い行では、行の中を先に進みます (`j` `k` `Ctrl-d` `Ctrl-f` も同じ) |
| `zh` / `zl` (`←` `→`) | 折り返さないときの横スクロール (`0` で戻す) |
| `r` / `:e` | 読み直し |
| `U` / `:upload` | 表示中のログを mclo.gs にアップロード (確認あり。[詳細](#mclogs-へのアップロード)) |

## プラグインタブ

`plugins/` の `.jar` / `.jar.disabled` を、MOD タブと同じ操作 (一覧・有効/無効・更新確認と適用・削除・書き出し・絞込/並べ替え・
依存の確認・アイコン表示) で管理します。違いは次のとおりです。

- メタデータは `plugin.yml` (`name` / `version` / `depend` = 必須依存。`softdepend` は任意なので警告しません) と
  `paper-plugin.yml` (`dependencies.server.<名前>.required`、省略時は必須)。依存の ID はプラグイン名で、大文字小文字を区別します。
- 更新確認は Modrinth のローダーを **サーバー種別** から決めます: Paper → `paper` `spigot` `bukkit` /
  Purpur → `purpur` `paper` `spigot` `bukkit` / Folia → `folia` / Spigot → `spigot` `bukkit` / Bukkit → `bukkit`。
  CurseForge はフィンガープリントで照合します (ローダーが未設定のファイルも対象)。クライアント専用の表示はありません。
- 削除・更新で退避したファイルは `plugins_backup/<時刻>/` に入ります (MOD は `mods_backup/`)。
  **プラグインのデータフォルダ (`plugins/<名前>/`) には一切触れません**。削除の確認文にもその旨が出ます。

## ワールドタブ

`level-name` のフォルダ、`<level>_nether` / `<level>_the_end`、`level.dat` を持つほかのフォルダを一覧します
(名前・ゲームバージョン・最終プレイ・サイズ。`level.dat` が無い/壊れている場合は「不明」)。
下にバックアップ一覧、その下に `<level>/datapacks` のデータパック一覧が出ます。`[` / `]` で操作するセクションを切り替えます。
時刻は UTC です。

| キー | 動作 |
| --- | --- |
| `b` / `:backup` | `backups/<level>-<YYYYMMDD-HHMMSS>.zip` を作成 (level と `_nether` / `_the_end`。`session.lock` は除く)。バックグラウンドで進捗 (ファイル数・バイト数) を表示 |
| `Esc` / `:backup cancel` | 実行中のバックアップ・復元を中止 (`.zip.part` は削除) |
| `R` (バックアップ欄) | そのバックアップで復元 |
| `dd` (バックアップ欄) | バックアップを **完全に削除** (確認あり) |
| `Space` (データパック欄) | `datapacks/` ⇔ `datapacks.disabled/` の移動で有効/無効 (再起動か `/reload` で反映) |
| `r` | 再読込 |

- バックアップは `.zip.part` に書いて、完了後に名前を変えます。サーバー起動中 (推定) で、コマンドを送れない (サーバータブの送信先が `なし`) ときは
  `サーバー起動中です。バックアップが不完全になる可能性があります。続けますか? (y/n)` と確認します。
- サーバーが動いていて**コマンドを送れる** (このTUIから起動した / RCON が使える) ときは、確認の代わりに
  `save-off` → `save-all flush` を送り、`Saved the game` が出るまで (最大 15 秒) 待ってからバックアップし、
  **成功・失敗・中止のどれでも最後に必ず `save-on`** を送ります。バックアップ中は自動保存を一時停止している旨をタイトルに表示します
  (TUI を終了するときも、止めたままなら `save-on` を送ってから終わります)。コマンドを送れなかったときはバックアップを取りやめます。復元は起動中は常に拒否します。
- 復元は起動中 (推定) だと拒否します。手順: zip を検査 (絶対パス・`..` を含むものは拒否) → サーバーフォルダ内の一時フォルダへ展開し
  `level.dat` を確認 → 現在のフォルダを `<名前>.before-restore-<時刻>` へ改名 → 展開したフォルダを所定の場所へ改名。
  入れ替えより前に失敗しても現在のワールドは変わらず、入れ替えの途中で失敗したら改名を元に戻します。
  **現在のワールドは削除しません** (不要なら手動で消してください)。

## プレイヤータブ

`[` / `]` で ホワイトリスト (`whitelist.json`) / OP (`ops.json`) / BAN (`banned-players.json`) / IP BAN (`banned-ips.json`) を切り替えます。
上部に `server.properties` の `online-mode` と `white-list` を表示します。

| キー | 動作 |
| --- | --- |
| `a` | 追加 (プレイヤー名、IP BAN は IP アドレス。BAN は続けて理由を入力 (空でも可)。期限は `forever`、実行者は `mcsrv-tui`) |
| `Enter` (OP) | 権限レベルを 1→2→3→4→1 と切り替え |
| `p` (OP) | `bypassesPlayerLimit` を切り替え |
| `dd` | 削除 (確認あり) |
| `r` | 読み直し |

- UUID は `usercache.json` → (`online-mode=true` なら) Mojang API (`api.mojang.com`) → (`false` なら) オフライン UUID
  (`OfflinePlayer:<名前>` の MD5 から作る UUID v3。Minecraft と同じ) の順で決めます。Mojang で見つからなければ
  `プレイヤーが見つかりません`、登録済みの名前・UUID は追加せずメッセージだけ出します。
- 書き込みのたびにディスクから読み直して 1 件だけ変更し、元のファイルを `<ファイル>.bak` へ退避 (初回のみ)、
  一時ファイル + rename で保存します。知らないフィールドや順序はそのまま保ちます。壊れた JSON は上書きしません。
- コンソール / RCON でコマンドを送れるときは、変更をコマンドとして送ります。サーバー起動中 (推定) で**コマンドを送れない**ときだけ、ファイルへの書き込み (送信手段がないときの代替) の前に `サーバー起動中: コンソール / RCON が使えるときは変更をコマンドとして送ります。このファイル書き込みは送信手段がないときの代替で、サーバーが変更を上書きする可能性があります。続けますか? (y/n)` と確認します。
- サーバーが動いていて**コマンドを送れる** (このTUIから起動した / RCON が使える) ときは、ファイルを書かず、コマンドで変更します:
  `whitelist add|remove <名前>`、`op` / `deop <名前>`、`ban <名前> [理由]`、`pardon <名前>`、`ban-ip <IP> [理由]`、`pardon-ip <IP>`
  (UUID の解決はサーバーが行います。コマンドに改行などの制御文字は入れません)。約 1.5 秒後にファイルを読み直します。
  OP の権限レベル / bypass はコマンドで設定できないため、停止中だけファイルを書き換えられます (起動中はその旨を表示)。
  サーバーは自分のメモリ上のリストで上書きすることがあるため、確実に反映するにはサーバーのコンソールを使ってください。

## サーバータブ (起動・停止・コンソール)

サーバーを子プロセスとして起動し、出力をコンソールに流し、コマンドを送れます。

| キー / コマンド | 動作 |
| --- | --- |
| `S` / `:start` | 起動。EULA が未同意なら先に同意の確認 (`y/n`)。すでに起動しているようなら (ポート応答 / session.lock) 起動しません |
| `X` | 停止 (`サーバーを停止しますか? (y/n)`)。`:stop` は確認なしで同じ動作 |
| `:kill` | 強制終了 (`強制終了します。ワールドが破損する可能性があります。よろしいですか? (y/n)`) |
| `:restart` | 停止し、**正常終了 (終了コード 0)** したら起動 (異常終了なら再起動しません) |
| `:startcmd` | 起動コマンドと、その決まり方 (設定ファイル / 自動判定) を表示 |
| `U` / `:upload` | コンソールの内容を mclo.gs にアップロード (確認あり。[詳細](#mclogs-へのアップロード)) |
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

## コンフィグタブ

`config/`、`<level-name>/serverconfig/` (Forge / NeoForge のワールドごとのサーバー設定)、`defaultconfigs/` (Forge の既定値) を
左のツリー・右のビューアで閲覧します。存在しないフォルダは出さず、どれも無ければ `コンフィグフォルダが見つかりません` と表示します。
このタブは `e` を除いてファイルを書き換えません。

| キー | 動作 |
| --- | --- |
| `j` `k` `gg` `G` (数字つき可) | 移動 (ツリー・ビューアそれぞれ。`Ctrl-d` / `Ctrl-u` で半ページ) |
| `l` | ツリー: フォルダを開く / ファイルをビューアに表示 (フォーカスはそのまま) |
| `Enter` | ツリー: フォルダの開閉 / ファイルを表示してビューアへフォーカス |
| `h` | ツリー: フォルダを閉じる / 親へ移動 |
| `/` `?` `n` `N` | ツリーではファイル名の検索 (必要なフォルダは自動で開く)、ビューアではファイル内の検索 (一致をハイライト) |
| `zh` / `zl` / `←` / `→` | ビューアの横スクロール (`0` で戻す) |
| `Esc` | ツリーへ戻る |
| `Ctrl-w h` / `Ctrl-w l` / `Ctrl-w w` | ツリー / ビューアへ移動 / 切り替え (`Tab` / `Shift-Tab` は常にタブの切り替え) |
| `e` | `$VISUAL` → `$EDITOR` (無ければ `vi`、Windows は `notepad`) で開く |
| `r` | ツリーと開いているファイルを読み直し (タブを開いたときも自動) |

- ビューアは行番号つきで、`.toml` `.json` `.json5` `.properties` `.cfg` `.yml` `.yaml` `.snbt` `.txt` を簡易に色付けします
  (コメントは暗く、キー・セクション見出し・文字列・数値/真偽値を色分け。1 行ごとの解析なので複数行のコメントや文字列は対象外で、
  解釈できない書き方でも色が付かないだけです)。タイトルに相対パス・サイズ・更新時刻を表示します。
- 2 MB を超えるファイルと、バイナリ (NUL バイトを含む、または UTF-8 として読めない部分が多い) のファイルは中身を出さず、サイズと種類だけ表示します。
- `e` はエディタの間だけ TUI を閉じ (入力の読み取りも止めます)、終了後に画面を作り直してファイルを読み直します。
  エディタは空白区切りの引数つき (`code -w` など) でも指定できます。起動に失敗したときはエラーを表示します。
  サーバー起動中 (推定) の場合は終了後に `サーバー起動中: 再起動するまで反映されないことがあります` と表示します。

## mclogs へのアップロード

ログを [mclo.gs](https://mclo.gs/) にアップロードして、URL で共有できます。

- ログタブで `U` (または `:upload`): いま表示しているファイル (`latest.log`、古い `.log` / `.log.gz` は展開して、クラッシュレポートも) を送ります。
- サーバータブで `U` (または `:upload`): コンソールの内容を (ANSI の色を除いて) 送ります。
- 送る前に必ず確認が出ます。例: `latest.log (1,234行, 210 KB) を mclo.gs に公開アップロードします。URL を知っている人は誰でも閲覧できます (IP アドレス等は自動で伏せられます)。よろしいですか? (y/n)`
- 10 MiB または 25,000 行を超えるときは、**最後の行**から入る分だけを送り、先頭に `[mcsrv-tui] truncated: showing last N of M lines` の 1 行を付けます (確認の文にも書かれます)。
- 通信はバックグラウンドで行い (`アップロード中…`)、UI は止まりません。成功すると URL をメッセージ行に表示し、OSC 52 でクリップボードにコピーします (対応していない端末では何も起きません)。
- 送るのはログ本文のほか、`source` (`mcsrv-tui`) と、サーバーの種類・MC バージョン・ローダーのバージョン・mcsrv-tui のバージョン (メタデータ) です。
- 失敗 (通信エラー・HTTP エラー・レート制限) したときは、サーバーが返した `error` をメッセージ行に出します。履歴には残りません。

### 履歴 (`:uploads`)

アップロードした URL の一覧を新しい順に表示します (日時・ファイル・URL・期限。期限切れは暗く表示)。

| キー | 動作 |
| --- | --- |
| `j` `k` `gg` `G` | 移動 |
| `y` | URL をコピー (OSC 52) |
| `o` | ブラウザで開く (`xdg-open` / `open` / `start`。できる範囲で) |
| `dd` | mclo.gs からこのログを削除 (確認あり)。成功するか 404 (すでに無い) なら履歴からも消します |
| `Esc` `q` | 閉じる |

履歴は `$XDG_STATE_HOME/mcsrv-tui/uploads.json` (未設定なら `~/.local/state/mcsrv-tui/`、Windows は `%LOCALAPPDATA%\mcsrv-tui\`) に、
`{id, url, raw, token, file, server_dir, created, expires}` の形で保存します (Unix ではパーミッション 0600)。
`token` は削除のために必要で、作成時にしか返されません。画面やログには出しません。

API の基準 URL は Lua で変えられます (セルフホスト用): `mcsrv.set_option("mclogs_api", "https://api.example.org")`。

### 注意 (プライバシー)

- アップロードしたログは **URL を知っている人なら誰でも読めます** (公開)。
- mclo.gs は IP アドレス・アクセストークン・パスに含まれる OS のユーザー名を自動で伏せますが、**プレイヤー名は伏せられません**。
- ログは 90 日で削除されます。早く消したいときは `:uploads` から `dd` で削除してください。

## Modrinth タブ (検索・閲覧・導入)

サーバーモードの最後 (9 番目) のタブで、[Modrinth](https://modrinth.com/) のプロジェクトを検索して中身を読めます。
ここから MOD / プラグインを導入することもできます (下の「導入」)。

- 初めて開くと人気順の一覧を読み込みます (`--offline` のときは読みません。`i` か `r` で明示的に読み込めます)。
- `i` (または `:mr <検索語>`。どのタブからでも使えます) で検索語を入力し、`Enter` で検索します。空なら人気順です。入力のたびには通信しません。
- 既定の絞り込みはサーバーから決めます: 種別は MOD サーバーなら `mod`、Paper 系なら `plugin` (MOD とプラグインの両方のタブがあるときは `t` で切り替え)。
  `F` で「対応のみ」(MC バージョン `versions:` とローダー `categories:` で絞る。Quilt は Fabric も、Paper 系は更新確認と同じ互換リスト) と「すべて」を切り替えます。
- `s` で並び順 (関連度 → ダウンロード数 → フォロー数 → 新着 → 更新順) を切り替えます。タイトルに検索語・種別・絞り込み・並び順・件数を表示します。
- 一覧の行: タイトル / 作者 / ダウンロード数 (`1.2M`) / フォロー数 / `S:`(サーバー側) `C:`(クライアント側) (`R` 必須 `O` 任意 `-` 非対応) / 更新日。
  クライアント専用は行頭に `C`、導入済み (更新確認で Modrinth のプロジェクトと識別できた MOD / プラグイン) は `導入済み` と表示します。
- 末尾までカーソルを動かすと次のページ (20 件ずつ) を自動で読み込みます。`r` で最初から読み直します。
- `Enter` で詳細: 説明・本文 (Markdown を簡易表示。見出しは太字、リストは `•`、コードは暗く、リンクは文字のみ、HTML タグは除去、画像は `[画像]`)・ライセンス・カテゴリ・動作環境・リンク・公開 / 更新日と、バージョン一覧 (種別・日付・ダウンロード数・必須依存の数。導入済みのバージョンに印)。
  「対応のみ」のときはバージョン一覧も MC バージョンとローダーで絞り、詳細の中で `F` を押すと取り直します。`Esc` / `h` で一覧に戻ります。アイコンは、端末が画像表示に対応していれば詳細の左上に表示します。
- `o` でプロジェクトページ (`https://modrinth.com/<種別>/<slug>`) をブラウザで開き、`y` で URL をコピーします (OSC 52)。
- 通信はすべてバックグラウンドで行い、古い応答は捨てます。検索ページとプロジェクト詳細はメモリ内にキャッシュします。エラーはメッセージ行に出ます。
- MOD / プラグインタブで `gm` を押すと、選択中のものの Modrinth ページへ移ります。更新確認で Modrinth のプロジェクトと識別できていればその詳細を直接開き、
  識別できていなければ (CurseForge のみ・未確認など) 名前で検索します。そこで `Esc` / `h` を押すと Modrinth タブの一覧に戻ります (元のタブへは `gt` などで戻ります)。

### 導入

- 一覧で `I`: 選んだプロジェクトの、サーバー (MC バージョンとローダー) に対応する最新のバージョンの導入を確認します。
  詳細では `]` / `[` でバージョンを選び (選択中の行が反転)、`I` でそのバージョンを導入します。
- 先に確認 (`y` / `n`) が出ます。ファイル名・バージョン・導入先 (`mods/` か `plugins/`) を表示し、すでに導入済みなら置き換わること
  (古い jar は `mods_backup/` または `plugins_backup/` に退避。無効 (`.jar.disabled`) のものは無効のまま置き換え) も書きます。
  サーバーに非対応のバージョン (「すべて」にして選んだ場合) は、確認の中で警告するだけで止めません。
- 必須の依存 (`required`) で未導入のものは、サーバーに対応する最新版を探して一緒に導入します (確認の文に一覧を出します。対応する版が無いものはその旨を表示します)。
  依存は 1 段だけ解決します (依存の依存は辿りません)。
- ダウンロードは更新の適用と同じ処理です: `.part` に書き、SHA1 を検証してから差し替えます (失敗したら元に戻し、何も変えません)。SHA1 が無いファイルは導入しません。
- 終わると MOD / プラグイン一覧を読み直します。サーバーは再起動するまで反映されません (起動中ならその旨をメッセージに出します)。実行中に終了するときは完了を待ちます。
- `--offline` では導入できません。
- API の基準 URL は Lua で変えられます: `mcsrv.set_option("modrinth_api", "http://127.0.0.1:8080")` (テスト用のモックなど)。

## ファイルのダウンロード (`:wget`)

```
:wget <URL> [保存先]
:wget cancel
```

外部の `wget` は使いません (Windows でも同じように動きます)。引数なしの `:wget` は URL の入力欄を開きます。貼り付けもできます。

- 保存先はサーバーのフォルダからの相対パスです。末尾が `/` か既にあるフォルダなら「その中」、それ以外はファイル名です。
  `..` や絶対パス、リンクで外へ出る指定はできません。`Tab` でフォルダを補完できます。
- 省略すると、MOD / プラグインタブではそのフォルダ、それ以外では `.jar` はサーバー種別に応じて `mods/` か `plugins/`、ほかはサーバーの直下です。
- ファイル名は指定、`Content-Disposition`、URL の末尾の順に決めます。
- 書き込む前に、ホスト (転送先)・ファイル名・サイズ・保存先・置き換えの有無を表示して確認します (既定は No)。
- 受け取り中は `<名前>.part` に書き、進み具合を下の行に表示します。終わると名前を変え、サイズと SHA-256 を知らせます (`:messages` に全体)。
- 同じ名前のファイルは、jar なら `mods_backup` / `plugins_backup`、ほかは `<名前>.bak-<日時>` に残してから置き換えます。
  サーバーの稼働中は、`mods/` `plugins/` のファイルと `server.jar` は置き換えません。
- `.jar` / `.zip` は形式を確かめます。ダウンロードしたものは実行も展開もしません。
- `http` / `https` のみ、転送は 5 回まで (https から http は不可)、上限 2 GiB です。
  送るのはアプリ名の User-Agent だけで、表示やログに URL の `?` 以降は出しません。
- Modrinth / CurseForge のページの URL ではなく、ファイルの URL を指定してください (MOD は Modrinth タブが便利です)。

## MOD タブ

以下は MOD タブ (MOD のみモードでは画面全体。プラグインタブも同じキーです) のキーです。

## 更新の適用とバックアップ

`U` (選択行、範囲選択中はその範囲) または `:update` / `:update all` で更新を適用します。
必ず確認 (`N件を更新します。よろしいですか? (y/n)`) が出ます。`:update all` は絞込に関係なく、
更新可能な全ての MOD が対象です。

1. 新しいファイルを `<mods>/<ファイル名>.part` にダウンロード
2. SHA1 を検証 (ハッシュが無い・不一致なら失敗。`.part` は削除)
3. 旧ファイルを `<mods の親フォルダ>/mods_backup/<YYYYMMDD-HHMMSS>/` (UTC) へ移動
4. `.part` を正式な名前へリネーム (無効にしていた MOD は `.jar.disabled` のまま)

失敗した項目は旧ファイルがそのまま残ります。`u` で更新操作ごと元に戻せます
(新しいファイルは `mods_backup/<時刻>/undone/` へ退避され、`Ctrl-r` で戻せます。再ダウンロードはしません)。

- Modrinth で新たに必須になった依存 MOD があれば、更新後に警告します (自動インストールはしません)。
- **CurseForge の制限**: 配布者が API 経由のダウンロードを許可していない MOD は `downloadUrl` が空で、
  `手動DL必要: <ページURL>` と表示されて更新されません。ブラウザで手動ダウンロードしてください。
- 更新の適用中は他の操作 (切替・再読込など) を受け付けません。

## 依存関係とクライアント専用

- 表の記号列: `⚠` = 必須依存が不足、`C` = クライアント専用。
  選択行に不足があれば下の行に `依存不足: a, b` と表示します。
- 依存の確認は **ID の有無だけ** で、バージョン範囲は見ません。有効な MOD だけが ID を提供し、有効な MOD だけを検査します
  (Fabric の `provides` / 内包 jar、Forge・NeoForge の jarjar の ID も提供とみなします)。
- ほかの有効な MOD が依存している MOD を無効にしようとすると
  `Sodium Extra が Sodium に依存しています。無効にしますか? (y/n)` と確認します (undo/redo は確認しません)。
- クライアント専用は jar のメタデータ (`environment: client` など) と、Modrinth の `server_side: unsupported` から判定します。

## 絞込と並べ替え

`F` で絞込 (全て → 更新あり → 無効 → 未発見 → 依存不足 → クライアント専用)、`s` で並び順
(名前 → 状態 → 更新 → 元) を切り替えます。`:filter all|update|disabled|notfound|deps|client`、
`:sort name|status|update|source` でも指定できます。現在の設定は上部のタイトルに表示されます。
移動・検索・範囲選択・書き出しは表示中の行が対象です。

## 書き出し

`:export md|csv|json [パス]` で **表示中の行** (絞込・並べ替え後) を書き出します。
パスを省略すると、カレントディレクトリの `./mods-list.<拡張子>` に書きます (先頭の `~` は展開されます)。
項目: enabled, name, mod_ids, version, latest, status, source, client_only, missing_deps, file_name, sha1。

### MOD タブのキーバインド

`:h` または `F1` でもアプリ内ヘルプを表示できます。

#### 移動

| キー | 動作 |
| --- | --- |
| `j` `k` `↓` `↑` | 1 行移動 (`5j` のように数字を前置できます) |
| `gg` / `G` | 先頭 / 末尾 (`12G`・`3gg` でその行へ) |
| `Ctrl-d` / `Ctrl-u` | 半ページ下 / 上 |
| `Ctrl-f` `PageDown` / `Ctrl-b` `PageUp` | 1 ページ下 / 上 |
| `H` `M` `L` | 画面の上 / 中 / 下 |
| `Home` / `End` | 先頭 / 末尾 |

#### 操作

| キー | 動作 |
| --- | --- |
| `Space` / `Enter` | 有効/無効を切り替え |
| `v` / `V` | 範囲選択。移動で範囲を広げ、`Space`/`Enter` で範囲内をまとめて切り替え。`Esc`/`v`/`V` で解除 |
| `u` / `Ctrl-r` | 直前の切り替え・更新 (範囲選択や一括更新は 1 回分) を元に戻す / やり直す |
| `r` | 再読込 (更新チェックも再実行) |
| `dd` / `{n}dd` / 範囲選択で `d` | 削除 (確認あり)。ファイルは完全には消さず `mods_backup/<時刻>/` へ移動し、`u` で元に戻せます。他の有効な MOD が依存している場合は警告します |
| `i` | 右側のプレビュー欄を開閉 (アイコン・名前・バージョン・ID・ローダー・更新状況・依存不足・ファイル名・ページ URL)。端末が 80 桁未満のときは自動で隠れ、選択は記憶されます |
| `U` | 更新を適用 (選択行 / 範囲選択。確認あり) |
| `F` / `s` | 絞込 / 並び順を切り替え |
| `/` `?` | 前方 / 後方へインクリメンタル検索 (大文字小文字を区別せず、名前とファイル名が対象) |
| `n` / `N` | 次 / 前の一致へ |
| `q` `ZZ` `ZQ` `Ctrl-c` | 終了 |
| `Esc` | 入力途中の数字・プレフィックスを破棄 |

#### コマンド (`:`)

| コマンド | 動作 |
| --- | --- |
| `:q` `:q!` `:qa` `:wq` `:x` | 終了 |
| `:{数字}` / `:$` | その行 / 最終行へ移動 |
| `:e` `:e!` `:reload` | 再読込 |
| `:filter X` / `:sort X` | 絞込 / 並び順 |
| `:d` / `:delete` | 選択行を削除 |
| `:update` / `:update all` | 選択行 / 更新可能な全 MOD を更新 |
| `:export md\|csv\|json [パス]` | 表示中の行を書き出し |
| `:h` `:help` | ヘルプ |
| `:noh` `:nohlsearch` | 検索ハイライトを消す |

## メタデータの読み取り

`fabric.mod.json` → `quilt.mod.json` → `META-INF/neoforge.mods.toml` → `META-INF/mods.toml`
→ `mcmod.info` の順に調べます。どれも無ければファイル名を表示し、バージョンは `?` になります。
`${file.jarVersion}` のようなプレースホルダは `MANIFEST.MF` の `Implementation-Version` で置き換えます。

## プレビュー欄とアイコン

アイコンは、まず jar 内 (`fabric.mod.json` / `quilt.mod.json` の `icon`、`mods.toml` / `mcmod.info` の `logoFile`)
から読み、無ければ Modrinth の `icon_url` または CurseForge の `logo.thumbnailUrl` から取得します。
取得した画像は `$XDG_CACHE_HOME/mcsrv-tui/icons/` (無ければ `~/.cache/mcsrv-tui/icons/`、Windows は
`%LOCALAPPDATA%\mcsrv-tui\icons\`) にキャッシュされます。読み込みは選択行のみ、バックグラウンドで行います。
PNG / JPEG / WebP / GIF に対応し、SVG や読み込めないものは頭文字入りの枠を表示します。

- tmux 内で sixel / kitty を使うには `set -g allow-passthrough on` が必要です。
- SSH 越しの場合、表示できる方式は手元の端末に依存します。うまく表示されないときは `--image-protocol halfblocks` を指定してください。

## 設定 (Lua)

キー割り当てと表示言語は Lua (5.4) で変えられます。設定ファイルは**信頼できるコード**として実行されます (Lua の標準ライブラリがそのまま使えます)。他人から受け取った設定は、中身を読んでから使ってください。サーバーのファイルを書き換える API は用意していません (コマンドの送信は、サーバータブと同じ送信手段 = 標準入力 / RCON を通ります)。

### 設定ファイルの場所

| OS | 既定の場所 |
|---|---|
| Linux / macOS | `$XDG_CONFIG_HOME/mcsrv-tui/init.lua` (無ければ `~/.config/mcsrv-tui/init.lua`) |
| Windows | `%APPDATA%\mcsrv-tui\init.lua` |

`--config <パス>` で場所を指定できます。**サーバーのフォルダ (や作業ディレクトリ) の `init.lua` は読み込みません**。ファイルが無いときは既定のまま起動します (`--config` で指定したファイルが無いときだけエラーを出します)。

### 例

```lua
-- ~/.config/mcsrv-tui/init.lua
mcsrv.lang("en")                        -- 表示言語 ("ja" か "en")
mcsrv.leader("<Space>")                 -- <leader> を Space にする (既定は \)

-- 文字列の上書き (ID は :keymaps や README のアクション名とは別。src/i18n/catalog.rs の ID)
mcsrv.strings({ ["tab.logs"] = "Log files" })

-- アクションに割り当てる (コンテキスト, キー, アクション名)
mcsrv.keymap.set("normal", "J", "cursor.down")
mcsrv.keymap.set("normal", "<C-j>", "page.half_down")
mcsrv.keymap.set("global", "<leader>w", "tab.next")
mcsrv.keymap.del("global", "ZZ")        -- 既定の割り当てを消す

-- 関数に割り当てる
mcsrv.keymap.set("global", "<leader>s", function(ctx)
  -- ctx.count: 数字の前置 (無ければ nil), ctx.tab: "mods" など, ctx.selection: 選択中の名前 (MOD / プラグイン)
  local ok, why = mcsrv.send("say saving...")   -- サーバーへコマンド (送れなければ false と理由)
  if ok then
    mcsrv.notify("sent")
  else
    mcsrv.notify(why, "error")
  end
end)

mcsrv.keymap.set("global", "<leader>l", function()
  mcsrv.tab("logs")                     -- タブ名か番号 (1 始まり) へ移動
  mcsrv.action("cursor.bottom")         -- アクションを実行 (第 2 引数はカウント)
end)

-- 自分の言語を作る (足りない ID は ja になる)
mcsrv.define_lang("xx", { ["tab.overview"] = "Home" })
```

### API

| 関数 | 説明 |
|---|---|
| `mcsrv.lang(name)` | 表示言語。`"ja"` / `"en"` / `define_lang` で作った名前 |
| `mcsrv.strings(table)` | 文字列の上書き `{ [id] = "text" }` (どの言語でも最優先)。`{name}` の形のプレースホルダはそのまま使えます |
| `mcsrv.define_lang(name, table)` | 言語を追加。無い ID は ja で表示 |
| `mcsrv.keymap.set(context, lhs, rhs)` | `rhs` はアクション名 (文字列) か関数 |
| `mcsrv.keymap.del(context, lhs)` | 割り当てを消す (消えたら true) |
| `mcsrv.keymap.list(context)` | `{ {lhs=, action=} または {lhs=, lua=true}, ... }` |
| `mcsrv.leader(key)` | `<leader>` のキー (以降の `set` に効く) |
| `mcsrv.send(cmd)` | 関数の中で使う。コマンドを送る。送信手段が無いときは `false, 理由` |
| `mcsrv.notify(msg [, "error"])` | メッセージ行に表示 (`:messages` にも残る) |
| `mcsrv.action(name [, count])` | アクションを実行 |
| `mcsrv.tab(name_or_index)` | タブを切り替える |
| `mcsrv.set_option("mclogs_api", url)` | mclo.gs の API の基準 URL (既定 `https://api.mclo.gs`) |
| `mcsrv.set_option("modrinth_api", url)` | Modrinth の API の基準 URL (既定 `https://api.modrinth.com`) |
| `mcsrv.set_option("mcstatus_api" / "mcsrvstat_api" / "ip_api", url)` | 疎通確認の API の基準 URL (既定 `https://api.mcstatus.io` / `https://api.mcsrvstat.us` / `https://api.ipify.org`) |

キーは Vim 風に書きます: `a` `G` `gg` `dd` `<C-d>` `<S-Tab>` `<Space>` `<CR>` `<Esc>` `<F1>` `<Up>` `<leader>` など。複数キーの割り当て (`gg` `<leader>x` `<C-w>h`) は、入力途中のキーが画面右下 (showcmd) に出ます。同じ文字列が割り当ての先頭にも途中にもなるとき (`g` と `gg`) は、次のキーが来た時点で決まります (タイムアウトはありません)。`Esc` で途中の入力を取り消せます。数字の前置 (`5j`, `3gt`) は共通で、アクションに渡されます。

コマンドライン・検索・値の編集・コンソール入力・`y/n` の確認といった**文字を入力している間は、割り当ては効きません**。

キーの解決順は「タブ固有のコンテキスト → `visual` (範囲選択中) → `normal` → `global`」です (MOD タブは `mods`、プラグインタブは `plugins` → `mods`、コンフィグのビューアは `config.viewer` → `config`、Modrinth タブは `modrinth` (詳細画面では `modrinth.detail` → `modrinth`))。ヒントとヘルプは有効な割り当てから作られます。`:keymaps` で今のタブで有効な割り当て (スクロールできます)、`:messages` で最近のメッセージとエラーを見られます。`:source` で設定を読み直します (キー割り当てと文字列を既定に戻してから、もう一度実行します)。

### エラーの扱い

- Lua の実行時エラー・構文エラーがあっても、起動はします。**エラーより前に適用された設定はそのまま残り**、エラーより後の行は実行されません。
- 不正な引数 (未知のコンテキスト / アクション / キー表記) は、その 1 回の呼び出しをエラーとして記録して、スクリプトは続けて実行します。
- エラーは `init.lua:12: ...` の形でメッセージ行に出て (複数あるときは先頭 + 件数)、`:messages` にすべて残ります。
- Lua は UI スレッドで動き、1 回の実行 (読み込み・キーに割り当てた関数) には約 200 ms の時間制限があります。超えると打ち切ってエラーにします。

### コンテキストとアクション

`mcsrv-tui --list-actions` でも同じ一覧を表示します (`コンテキスト / アクション名 / 既定のキー / 説明`)。

```text
[global]
  tab.next                 gt <Tab>               次のタブ (3gt で 3 番目へ)
  tab.prev                 gT <S-Tab>             前のタブ
  quit                     q ZZ ZQ                終了
  help                     <F1>                   ヘルプ
  cancel                   <Esc>                  取消 / 入力中の数字・プレフィックスを破棄
  interrupt                <C-c>                  終了 (入力中は取消)
  cmdline                  :                      コマンドラインを開く
[normal]
  cursor.down              j <Down>               1 行下 (数字を前置: 5j)
  cursor.up                k <Up>                 1 行上
  cursor.top               gg                     先頭へ (3gg で 3 行目)
  cursor.bottom            G                      末尾へ (12G で 12 行目)
  cursor.first             <Home>                 先頭へ
  cursor.last              <End>                  末尾へ
  page.half_down           <C-d>                  半ページ下
  page.half_up             <C-u>                  半ページ上
  page.down                <C-f> <PageDown>       1 ページ下
  page.up                  <C-b> <PageUp>         1 ページ上
  search.forward           /                      前方検索
  search.backward          ?                      後方検索 (検索できない画面ではヘルプ)
  search.next              n                      次の一致
  search.prev              N                      前の一致
  undo                     u                      元に戻す
  redo                     <C-r>                  やり直す
[visual]
  visual.delete            d                      選択範囲を削除
[overview]
  overview.reload          r                      再読込
[mods]
  screen.top               H                      画面の上へ
  screen.middle            M                      画面の中央へ
  screen.bottom            L                      画面の下へ
  mods.toggle              <Space> <CR>           有効/無効を切り替え (範囲選択中は一括)
  visual.toggle            V v                    範囲選択の開始/終了
  mods.update              U                      更新を適用 (選択行・範囲)
  mods.filter_cycle        F                      絞込を切り替え
  mods.sort_cycle          s                      並び順を切り替え
  mods.preview             i                      プレビュー欄の表示/非表示
  mods.reload              r                      再読込 (更新チェックも再実行)
  mods.modrinth            gm                     Modrinth のページへ (識別できなければ名前で検索)
  mods.delete              dd                     削除 ({n}dd で複数。確認あり)
[plugins]
[settings]
  settings.toggle_bool     <Space>                真偽値を切り替え (選択式は次の候補)
  settings.edit            <CR> c                 値を編集
[logs]
  logs.filter_cycle        f                      絞込を切り替え (ALL → WARN以上 → ERROR)
  logs.open                o                      ファイル選択
  logs.reload              r                      読み直す
  logs.upload              U                      表示中のログを mclo.gs にアップロード (確認あり)
  scroll.left              zh                     横スクロール (左)
  scroll.right             zl                     横スクロール (右)
  scroll.left_cols         <Left>                 左へ 8 桁スクロール
  scroll.right_cols        <Right>                右へ 8 桁スクロール
  scroll.reset             0                      横スクロールを戻す
  wrap.toggle              w                      長い行の折り返しを切り替え
  scroll.line_down         <C-e>                  1 行下へ (長い行は行の中を進む)
  scroll.line_up           <C-y>                  1 行上へ
[worlds]
  worlds.section_prev      [                      前のセクション
  worlds.section_next      ]                      次のセクション
  worlds.backup            b                      ワールドのバックアップを作成
  worlds.reload            r                      再読込
  worlds.restore           R                      (バックアップ欄) 選んだバックアップで復元
  worlds.delete_backup     dd                     (バックアップ欄) バックアップを削除 (確認あり)
  worlds.toggle_pack       <Space>                (データパック欄) 有効/無効
[players]
  players.list_prev        [                      前のリスト
  players.list_next        ]                      次のリスト (ホワイトリスト / OP / BAN / IP BAN)
  players.add              a                      追加
  players.reload           r                      ファイルを読み直す
  players.op_level         <CR>                   (OP) 権限レベルを切り替え
  players.bypass           p                      (OP) bypassesPlayerLimit を切り替え
  players.delete           dd                     削除 (確認あり)
[config]
  config.open              l <Right>              フォルダを開く / ファイルを表示
  config.enter             <CR>                   開く (ファイルならビューアへ移動)
  config.parent            h <Left>               閉じる / 親へ
  config.edit              e                      外部エディタで開く
  config.reload            r                      再読込
  config.win_left          <C-w>h                 ツリーへ移動
  config.win_right         <C-w>l                 ビューアへ移動
  config.win_next          <C-w>w                 ツリー/ビューアを切り替え
[config.viewer]
  scroll.left              zh                     横スクロール (左)
  scroll.right             zl                     横スクロール (右)
  scroll.left_cols         <Left>                 左へ 8 桁スクロール
  scroll.right_cols        <Right>                右へ 8 桁スクロール
  scroll.reset             0                      横スクロールを戻す
[server]
  server.start             S                      起動
  server.stop              X                      停止 (確認あり)
  server.input             i                      コマンド入力
  logs.upload              U                      コンソールの内容を mclo.gs にアップロード (確認あり)
  scroll.left              zh                     横スクロール (左)
  scroll.right             zl                     横スクロール (右)
  scroll.left_cols         <Left>                 左へ 8 桁スクロール
  scroll.right_cols        <Right>                右へ 8 桁スクロール
  scroll.reset             0                      横スクロールを戻す
  wrap.toggle              w                      長い行の折り返しを切り替え
  scroll.line_down         <C-e>                  1 行下へ (長い行は行の中を進む)
  scroll.line_up           <C-y>                  1 行上へ
[modrinth]
  modrinth.install         I                      導入 (一覧: 最新の対応版 / 詳細: 選択中のバージョン)
  modrinth.search          i                      検索語を入力 (Enter で検索)
  modrinth.open            <CR>                   詳細を開く
  modrinth.filter          F                      対応のみ / すべて
  modrinth.sort            s                      並び順を切り替え
  modrinth.type            t                      MOD / プラグインを切り替え
  modrinth.reload          r                      読み直す
  modrinth.browser         o                      プロジェクトページをブラウザで開く
  modrinth.copy            y                      プロジェクトの URL をコピー
[modrinth.detail]
  modrinth.next_version    ]                      次のバージョンを選ぶ
  modrinth.prev_version    [                      前のバージョンを選ぶ
  modrinth.back            <Esc> h                結果の一覧へ戻る```

## アドオン

Lua でコマンド、イベント、タイマー、独自タブなどを足せます。
`mcsrv-tui --new-addon my-addon` でひな形を作り、`:addons` で管理します。
アドオンは設定フォルダの `mcsrv-tui/addons/` からだけ読み込み、**信頼できるコードとして実行されます**
(サンドボックスはありません)。
公開されているアドオンや同梱のアドオンは `mcsrv-tui --install-addon <kubejs | owner/repo>`
(TUI では `:addon install`) で入れ、`--update-addons` で更新します。詳しくは [docs/addons.md](docs/addons.md)、例は [examples/addons/](examples/addons/) を見てください。

## 開発

手元のチェックアウトをビルドして、開発用のコマンド `mcsrv-tui-dev` として登録できます
(リリース版の `mcsrv-tui` と共存します。`--name mcsrv-tui` でその名前にもできます)。

```sh
scripts/dev-install.sh               # Linux / macOS: ~/.local/bin にビルド結果へのリンクを置く
scripts/dev-install.sh --add-path    # ~/.local/bin が PATH に無ければシェルの設定に追記
scripts/dev-install.sh --uninstall   # 削除
```

```powershell
# Windows (PowerShell): %LOCALAPPDATA%\mcsrv-tui\bin にコピーし、ユーザーの PATH に追加
powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -AddPath
powershell -ExecutionPolicy Bypass -File scripts\dev-install.ps1 -Uninstall
```

Linux / macOS ではリンクなので、以後は `cargo build --release` するだけで `mcsrv-tui-dev` も新しくなります。
Windows ではコピーなので、コードを変えたらスクリプトを再実行してください。
オプションは `scripts/dev-install.sh --help`、PowerShell 版は `-Name` / `-BinDir` / `-DebugBuild` / `-AddPath` / `-NoAddPath` / `-Uninstall` です。

```sh
cargo test
cargo clippy --all-targets
cargo fmt
```

API クライアントのテストはローカルのモックサーバーに対して実行します (実サービスへの通信はしません)。

## リリースの作り方 (開発者向け)

1. `Cargo.toml` の `version` を上げてコミットし、`main` に入れる。
2. 同じバージョンのタグを打って push する (タグと `Cargo.toml` のバージョンが違うとビルドが失敗します)。

```sh
git tag v0.2.0
git push origin v0.2.0
```

GitHub Actions (`.github/workflows/release.yml`) が ubuntu 上で Linux 向け (x86_64 / aarch64) にビルドし、Release を作ってファイルを添付します。
Actions のページから手動実行 (Run workflow) した場合は、ビルドだけを行い、成果物は実行結果の Artifacts に置かれます (Release は作りません)。

## ライセンス

MIT ライセンスです。詳細は [LICENSE](LICENSE) を参照してください。
