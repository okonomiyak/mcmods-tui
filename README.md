# mcmods-tui

Minecraft サーバーの `mods` フォルダを管理する、vim 風キーバインドの TUI です (Rust + ratatui)。

- フォルダ内の `.jar` / `.jar.disabled` を一覧表示 (名前・バージョン)
- Modrinth / CurseForge で更新を確認 (ファイルのハッシュで照合)
- `.jar` ⇔ `.jar.disabled` のリネームで有効/無効を切り替え
- 必須依存の不足 (⚠) とクライアント専用 MOD (C) の表示
- 絞込・並べ替え、一覧の書き出し (Markdown / CSV / JSON)
- 更新の適用 (ダウンロード → SHA1 検証 → 旧ファイルをバックアップ → 差し替え。`u` で取り消し可能)

## ビルドと実行

```sh
cargo build --release
./target/release/mcmods-tui [DIR] [--mc-version X] [--loader fabric|quilt|forge|neoforge] [--offline] [--image-protocol auto|halfblocks|sixel|kitty|iterm2|none]
```

| オプション | 説明 |
| --- | --- |
| `DIR` | mods フォルダ (省略時は `mods`)。フォルダでなければ起動前にエラー終了します |
| `--mc-version X` | 更新チェック対象の Minecraft バージョン。省略時は自動推定 |
| `--loader L` | 更新チェック対象のローダー (`fabric` / `quilt` / `forge` / `neoforge`)。省略時は自動推定 |
| `--offline` | ネットワークを使った更新チェックをしない |
| `--image-protocol P` | プレビュー欄のアイコン表示方式 (`auto` / `halfblocks` / `sixel` / `kitty` / `iterm2` / `none`)。`auto` は起動時に端末へ問い合わせ、判別できなければ halfblocks。`none` は文字情報のみ |
| `--export md\|csv\|json` | TUI を開かずに一覧を書き出して終了する (`--offline` でなければ更新チェックも行う) |
| `--output PATH` | `--export` の出力先 (省略時は標準出力)。エラーは標準エラーに出力し、終了コードは 0 以外 |

### MC バージョンとローダーの自動推定

`--mc-version` / `--loader` を指定しない場合は自動で推定します。ローダーは jar 内メタデータの多数決、
MC バージョンは Modrinth で識別できた jar の対応バージョンのうち最も多いものを使います
(Modrinth で見つからなければ CurseForge の照合結果から推定)。
推定した場合、右上のタイトルに `MC 1.20.1 / Fabric (自動推定)` のように表示されます。

### CurseForge

Modrinth で見つからなかった jar は CurseForge で照合します。環境変数 `CURSEFORGE_API_KEY` に
API キーを設定してください。未設定の場合、それらは「CFキー未設定」と表示されます。

```sh
CURSEFORGE_API_KEY=xxxxxxxx ./target/release/mcmods-tui ~/server/mods
```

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

## キーバインド

`:h` または `F1` でもアプリ内ヘルプを表示できます。

### 移動

| キー | 動作 |
| --- | --- |
| `j` `k` `↓` `↑` | 1 行移動 (`5j` のように数字を前置できます) |
| `gg` / `G` | 先頭 / 末尾 (`12G`・`3gg` でその行へ) |
| `Ctrl-d` / `Ctrl-u` | 半ページ下 / 上 |
| `Ctrl-f` `PageDown` / `Ctrl-b` `PageUp` | 1 ページ下 / 上 |
| `H` `M` `L` | 画面の上 / 中 / 下 |
| `Home` / `End` | 先頭 / 末尾 |

### 操作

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

### コマンド (`:`)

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
取得した画像は `$XDG_CACHE_HOME/mcmods-tui/icons/` (無ければ `~/.cache/mcmods-tui/icons/`、Windows は
`%LOCALAPPDATA%\mcmods-tui\icons\`) にキャッシュされます。読み込みは選択行のみ、バックグラウンドで行います。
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
