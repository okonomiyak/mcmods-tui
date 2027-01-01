# mcsrv-tui

日本語 | [English](README.en.md)

Minecraft サーバーのディレクトリを管理する、vim 風キーバインドの TUI です (Rust + ratatui)。
MOD / プラグインの更新と有効・無効、`server.properties` の編集、ログ、ワールドのバックアップ、
サーバーの起動とコンソールまで、1 つの画面にタブでまとめています。

```text
 1   2:MOD   3   4   5   6   7   8   9
┌ mods: …/server/mods ─ 絞込:全て 並び:名前 ──── MC ? / Fabric (自動推定) ┐
│       名前               バージョン    更新    元 ファイル              │
│▶ ●    Fabric API         0.92.0        -       -  fabric-api-0.92.0.jar │
│  ●    Lithium            0.11.2        -       -  lithium-0.11.2.jar    │
│  ○    Sodium             0.5.8         -       -  sodium-0.5.8.jar.disa…│
└ オフライン (照合しません) ───────────── 3件 | 有効 2 | 無効 1 | 更新 0 ┘
Space:切替 V:範囲 U:更新 F:絞込 s:並び :h ヘルプ      gt/Tab:次のタブ   1/3
```

## インストール

[Rust](https://rustup.rs/) (1.85 以降) があれば次の 1 行です。

```sh
cargo install --git https://github.com/okonomiyak/mcmods-tui --locked
```

Linux 向けのビルド済みファイル (x86_64 / ARM64) は
[Releases](https://github.com/okonomiyak/mcmods-tui/releases) にあります。
展開・チェックサム・更新の方法は [docs/install.md](docs/install.md) を見てください。

手元のチェックアウトを開発用コマンド `mcsrv-tui-dev` として登録するには、
`scripts/dev-install.sh` (Windows は `scripts\dev-install.ps1`) を使います ([docs/development.md](docs/development.md))。

## 起動

```sh
mcsrv-tui ~/server            # サーバーのフォルダを開く (省略時はカレントディレクトリ)
mcsrv-tui ~/server/mods       # MOD の一覧だけを開く
mcsrv-tui --offline ~/server  # 更新チェックをしない
```

サーバーのフォルダを指定するとタブ付きの画面になり、`mods` フォルダそのものを指定すると MOD の一覧だけになります。
Minecraft のバージョンとローダーは自動で推定します (`--mc-version` / `--loader` で指定もできます)。
CurseForge も照合するには、環境変数 `CURSEFORGE_API_KEY` を設定します。
オプションの一覧は [docs/tabs.md](docs/tabs.md#実行) と `--help` にあります。

## タブ

| タブ | できること | 詳細 |
| --- | --- | --- |
| 概要 | サーバー種別・バージョン、サイズ、EULA、起動状態、疎通確認 | [tabs](docs/tabs.md#概要タブ) |
| MOD / プラグイン | 更新確認と適用、有効/無効、削除、書き出し | [mods](docs/mods.md) |
| 設定 | `server.properties` を表で編集 | [tabs](docs/tabs.md#設定タブ-serverproperties) |
| ログ | 追従表示、過去ログ、mclo.gs へのアップロード | [tabs](docs/tabs.md#ログタブ) |
| ワールド | 一覧、バックアップ・復元、データパック | [tabs](docs/tabs.md#ワールドタブ) |
| プレイヤー | ホワイトリスト・OP・BAN | [tabs](docs/tabs.md#プレイヤータブ) |
| コンフィグ | MOD の設定ファイルの閲覧と外部エディタ | [tabs](docs/tabs.md#コンフィグタブ) |
| サーバー | 起動・停止、コンソール、コマンドの予測変換 | [server](docs/server.md) |
| Modrinth | 検索して導入 | [mods](docs/mods.md#modrinth-タブ-検索閲覧導入) |

systemd で動かしているサーバーにも対応します ([docs/systemd.md](docs/systemd.md))。

## よく使うキー

| キー | 動作 |
| --- | --- |
| `gt` / `Tab`, `gT`, `3gt` | 次 / 前 / 3 番目のタブ |
| `j` `k`, `gg` `G` | 移動 |
| `/`, `n` `N` | 検索、次 / 前の一致 |
| `Space` / `Enter` | 選択 (MOD では有効/無効の切り替え) |
| `V` | 範囲選択 |
| `u` | 元に戻す |
| `U` | MOD の更新を適用 (ログ・サーバータブでは mclo.gs にアップロード) |
| `dd` | 削除 (確認あり) |
| `r` | 再読込 |
| `:h` / `F1` | 表示中のタブのキー一覧 |
| `:wget <URL>` | ファイルをダウンロード |
| `:q` | 終了 |

## 表示の言語

日本語 (既定) と英語です。`:lang en` か `--lang en` で切り替えます。
[設定ファイル](docs/lua.md) (Lua) ではキー割り当てや文字列も変えられます。

## アドオン

Lua でコマンド、イベント、タイマー、独自タブなどを足せます。
`mcsrv-tui --new-addon my-addon` でひな形を作り、`:addons` で管理します。
アドオンは設定フォルダの `mcsrv-tui/addons/` からだけ読み込み、**信頼できるコードとして実行されます**
(サンドボックスはありません)。
公開されているアドオンや同梱のアドオンは `mcsrv-tui --install-addon <kubejs | owner/repo>`
(TUI では `:addon install`) で入れ、`--update-addons` で更新します。詳しくは [docs/addons.md](docs/addons.md)、例は [examples/addons/](examples/addons/) を見てください。

## ドキュメント

- [docs/](docs/README.md) 詳しい使い方の一覧

## ライセンス

MIT ライセンスです。詳細は [LICENSE](LICENSE) を参照してください。
