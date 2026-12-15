# mcsrv-tui

Minecraft サーバーのディレクトリを管理する、vim 風キーバインドの TUI です (Rust + ratatui)。
`mods` フォルダの管理 (更新確認・有効/無効・削除など) に加えて、サーバーの概要、
`server.properties` の編集、ログの閲覧を 1 つの画面にタブでまとめています。

- **概要**: サーバー種別・バージョン、ワールドのサイズ、EULA、起動状態 (推定)、最新のクラッシュレポート
- **MOD**: `.jar` / `.jar.disabled` の一覧、Modrinth / CurseForge での更新確認、有効/無効の切り替え、更新の適用、削除、アイコン表示
- **設定**: `server.properties` の表形式の編集 (型の検証つき。コメントや順序は保ったまま保存)
- **ログ**: `logs/latest.log` の追従表示、過去ログ (`.log` / `.log.gz`)・クラッシュレポートの閲覧

## ビルドと実行

```sh
cargo build --release
./target/release/mcsrv-tui [DIR] [--mc-version X] [--loader fabric|quilt|forge|neoforge] [--offline] [--image-protocol auto|halfblocks|sixel|kitty|iterm2|none]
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

### サーバーモードと MOD のみモード

- **サーバーモード**: `DIR` に `server.properties` / `eula.txt` / `mods/` / `plugins/` / サーバーの jar
  (`server.jar`、`paper-*.jar`、`fabric-server-launch.jar` など) のどれかがあると、サーバーのディレクトリとして開き、
  タブ (概要 / MOD / 設定 / ログ) を表示します。MOD 一覧の対象は `DIR/mods` です (無ければ MOD タブに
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
| `zh` / `zl` (`←` `→`) | 横スクロール (長い行は折り返さず、横スクロールで読みます。`0` で戻す)。`:set wrap` は未対応です |
| `r` / `:e` | 読み直し |

## MOD タブ

以下は MOD タブ (MOD のみモードでは画面全体) のキーです。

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

## 開発

```sh
cargo test
cargo clippy --all-targets
cargo fmt
```

API クライアントのテストはローカルのモックサーバーに対して実行します (実サービスへの通信はしません)。

## ライセンス

MIT ライセンスです。詳細は [LICENSE](LICENSE) を参照してください。
