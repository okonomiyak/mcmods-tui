# 設定 (Lua)

[← ドキュメント一覧](README.md)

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

-- 文字列の上書き (ID は :keymaps のアクション名とは別。src/i18n/catalog.rs の ID)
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
| `mcsrv.lang(name)` | 表示言語。`"ja"` / `"en"` / `define_lang` で作った名前 ([表示の言語](#表示の言語)) |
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
  modrinth.back            <Esc> h                結果の一覧へ戻る
```

## 表示の言語

内蔵の言語は日本語 (`ja`、既定) と英語 (`en`) です。OS のロケールからは選びません。

| 方法 | 効き方 |
| --- | --- |
| `--lang en` | その起動だけ |
| `init.lua` の `mcsrv.lang("en")` | 毎回 |
| `:lang en` | すぐに切り替え、状態フォルダに覚えます (`init.lua` は書き換えません) |

優先順は `--lang` > `init.lua` > 覚えている言語 > `ja` です。`init.lua` で言語を指定していても `:lang` はその起動の間は効き、
次の起動では `init.lua` の言語になります。引数なしの `:lang` は言語の一覧 (いまの言語に `*`) を表示し、`Tab` で補完できます。
`en_US`・`ja_JP.UTF-8` のような名前も受け付けます。

`mcsrv.define_lang("xx", { ["tab.overview"] = "Home" })` で自分の言語を足せます。無い ID は日本語で表示します。
`:lang xx` で選べます。文字列の ID は リポジトリの `src/i18n/catalog.rs` にあります。
