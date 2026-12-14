# mcmods-tui

Minecraft サーバーの `mods` フォルダを管理する、vim 風キーバインドの TUI です (Rust + ratatui)。

- フォルダ内の `.jar` / `.jar.disabled` を一覧表示 (名前・バージョン)
- Modrinth / CurseForge で更新を確認 (ファイルのハッシュで照合)
- `.jar` ⇔ `.jar.disabled` のリネームで有効/無効を切り替え

## ビルドと実行

```sh
cargo build --release
./target/release/mcmods-tui [DIR] [--mc-version X] [--loader fabric|quilt|forge|neoforge] [--offline]
```

| オプション | 説明 |
| --- | --- |
| `DIR` | mods フォルダ (省略時は `mods`)。フォルダでなければ起動前にエラー終了します |
| `--mc-version X` | 更新チェック対象の Minecraft バージョン。省略時は自動推定 |
| `--loader L` | 更新チェック対象のローダー (`fabric` / `quilt` / `forge` / `neoforge`)。省略時は自動推定 |
| `--offline` | ネットワークを使った更新チェックをしない |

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
| `u` / `Ctrl-r` | 直前の切り替え (範囲選択は 1 回分) を元に戻す / やり直す |
| `r` | 再読込 (更新チェックも再実行) |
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
| `:h` `:help` | ヘルプ |
| `:noh` `:nohlsearch` | 検索ハイライトを消す |

## メタデータの読み取り

`fabric.mod.json` → `quilt.mod.json` → `META-INF/neoforge.mods.toml` → `META-INF/mods.toml`
→ `mcmod.info` の順に調べます。どれも無ければファイル名を表示し、バージョンは `?` になります。
`${file.jarVersion}` のようなプレースホルダは `MANIFEST.MF` の `Implementation-Version` で置き換えます。

## 開発

```sh
cargo test
cargo clippy --all-targets
cargo fmt
```

API クライアントのテストはローカルのモックサーバーに対して実行します (実サービスへの通信はしません)。

## ライセンス

MIT ライセンスです。詳細は [LICENSE](LICENSE) を参照してください。
