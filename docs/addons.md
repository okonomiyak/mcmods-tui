# mcsrv-tui アドオン

Lua で mcsrv-tui に機能を足せます。コマンド、イベント、タイマー、独自タブ、HTTP、外部プログラムの実行が使えます。

> **注意 (信頼について)**
> アドオンは `init.lua` と同じ **信頼できるコード** として、Lua の標準ライブラリ (`os` `io` など) をすべて使って実行されます。
> あなたの権限で、ファイルの読み書きやプログラムの実行、通信ができます。
> 中身を読んで信頼できるものだけを入れてください。サンドボックスはありません。

## 置き場所

```
<設定フォルダ>/mcsrv-tui/addons/<名前>/
  addon.toml   名前やバージョン
  init.lua     本体
```

設定フォルダは `$XDG_CONFIG_HOME`、`~/.config`、Windows では `%APPDATA%` です。
`--addons-dir PATH` で場所を変えられ、`--no-addons` で読み込みを止められます。
**サーバーのフォルダやカレントディレクトリからは読み込みません。**

`addon.toml`:

```toml
name = "my-addon"      # フォルダ名と同じ。a-z 0-9 _ - のみ
version = "0.1.0"      # 必須
description = "説明"
author = "作者"
min_version = "0.1.0"  # 省略可。必要な mcsrv-tui の最低バージョン
```

## チュートリアル

1. ひな形を作ります (既にあるものは上書きしません)。

   ```sh
   mcsrv-tui --new-addon my-addon
   ```

   表示されたフォルダに、コマンド・イベント・タブが入った `init.lua` ができます。

2. TUI を起動せずに確認します。失敗すると終了コードが 0 以外になります。

   ```sh
   mcsrv-tui --check-addon ~/.config/mcsrv-tui/addons/my-addon
   ```

3. 起動すると、最後のタブの後ろに `my-addon` タブが増えます。`:my-addon Steve` で挨拶が出ます。

4. `init.lua` を書き換えたら `:addon reload` (または `:source`) で読み直します。

   ```lua
   local tab = mcsrv.ui.tab({
     id = "main",
     title = "時刻",
     hint = "r: 更新",
     render = function(ctx) return { "いま " .. os.date("%H:%M:%S") } end,
     on_key = function(key) if key == "r" then mcsrv.notify("更新") end end,
   })
   mcsrv.every(10, function() tab:refresh() end)
   ```

エラーは `:messages` にアドオン名つきで出ます。
完成した例は [`examples/addons/`](../examples/addons/) にあります
(`hello`: コマンドとポップアップ、`join-log`: 参加記録タブ、`auto-announce`: 定期お知らせ)。
使うにはフォルダごと `addons/` にコピーしてください。
KubeJS を使うサーバー向けの [`kubejs`](../examples/addons/kubejs/README.md) アドオンもあります。

## 公開されているアドオンを入れる

```sh
mcsrv-tui --install-addon kubejs                  # 本体に同梱のアドオン
mcsrv-tui --install-addon owner/repo              # GitHub の公開リポジトリ
mcsrv-tui --install-addon owner/repo/sub/dir@v1.0 # フォルダと版 (ブランチ・タグ・コミット) を指定
mcsrv-tui --install-addon ./my-addon              # 手元のフォルダ (パスの形で書く。CLI のみ)
mcsrv-tui --update-addons [名前]                  # 更新
```

TUI では `:addon install <取得元>` と `:addon update [名前]` です (`Tab` で補完できます)。

> アドオンはあなたの権限でプログラムの実行や通信ができます。**信頼できるものだけを入れてください。**

- 入れる前に、取得元・コミット・名前・バージョン・作者・説明・ファイル数を表示して確認します (既定は No)。
  `--yes` で省略できます。端末がないところでは `--yes` が必要です。
  確認した内容そのものを書き込みます。インストール中にアドオンのコードは実行しません。
- 取得元は同梱の名前、`owner/repo[/path][@ref]`、`https://github.com/owner/repo` (`/tree/<ref>/<path>` も可) です。
  `/` を含むブランチ名は `@ref` で指定してください。`--offline` では同梱と手元のフォルダだけ使えます。
- `addon.toml` がルート (指定のフォルダ) になければ `*/` と `addons/*/` を探します。複数あるときは指定の仕方を表示します。
- 上限はダウンロード 10 MiB、展開後 20 MiB、500 ファイルです。シンボリックリンクや危険なファイル名は拒否します。
- 同じ名前が別の取得元から入っている場合や、手で作ったフォルダの場合は上書きしません。
- 更新では、前のフォルダを `addons/` の隣の `addons_backup/<名前>-<日時>/` に残します (新しい方から 3 件)。
  自分で変更・追加・削除したファイルは確認のときに表示します。`mcsrv.store` のデータと有効/無効はそのままです。
- コミットを指定して入れたものは更新されません。
- 取得元の記録はアドオンのフォルダの `.mcsrv-install.toml` です。`--list-addons` と `:addons` にも表示します。

## 自分のアドオンを公開する

1. GitHub の**公開**リポジトリを作り、ルートに `addon.toml` と `init.lua` を置きます
   (1 つのリポジトリに複数置くなら `addons/<名前>/` に分けます)。
2. 版を分けたいときはタグを付けます (`v1.0.0` など)。`addon.toml` の `version` も上げてください。
3. 利用者には次の 1 行を案内します。

   ```sh
   mcsrv-tui --install-addon あなたの名前/リポジトリ名
   ```

非公開のリポジトリは取得できません (トークンは送りません)。

## 管理

| 操作 | 内容 |
| --- | --- |
| `:addons` | 一覧 (バージョン・状態・直近のエラー)。`Space` で有効/無効、`r` で再読み込み、`Enter` で詳細 |
| `:addon new <名前>` | ひな形を作る |
| `:addon enable <名前>` / `disable <名前>` | 有効/無効 (状態フォルダに保存) |
| `:addon reload` / `:source` | すべて読み直す |
| `--list-addons` | 一覧を表示して終了 |
| `--new-addon NAME` / `--check-addon PATH` | ひな形作成 / 読み込みの確認 |
| `:addon install <取得元>` / `--install-addon SOURCE` | インストール ([上の節](#公開されているアドオンを入れる)) |
| `:addon update [名前]` / `--update-addons [NAME]` | 更新 |

読み直し・有効化・無効化では Lua 全体を作り直します (`init.lua` も読み直し、タイマーや変数は初期化されます)。

## 読み込みの順番とキー

- 先に `init.lua`、次に有効なアドオンを名前順に読み込みます。
- キーの優先順位は **利用者の init.lua > アドオン > 組み込みの既定** です。
  利用者が割り当てたキーはアドオンから変えられません。2 つのアドオンが同じキーを使うと先の方が勝ちます。
  どちらも `:messages` に警告が出ます (同じ文脈の同じキー列だけを比べます)。
- アドオンごとに専用の環境があり、グローバル変数は他のアドオンから見えません。
  `require("util")` はまず自分のフォルダの `util.lua` / `util/init.lua` を探します。
- 壊れたアドオンは名前を表示して飛ばし、そのアドオンの登録は取り消します。

## API

`init.lua` で使える `mcsrv.keymap` `mcsrv.send` `mcsrv.notify` `mcsrv.action` `mcsrv.tab` `mcsrv.set_option`
`mcsrv.lang` などもそのまま使えます ([設定 (Lua)](lua.md))。
`mcsrv.lang()` を引数なしで呼ぶと、いまの言語 (`"ja"` / `"en"` / 自作言語名) が返ります。
下の API は `init.lua` からも使えます。

### アドオンの情報

`mcsrv.addon.name` / `.dir` / `.version`

### コマンド

```lua
mcsrv.command(name, function(args) ... end, { desc = "説明" })
```

`:name 引数` で呼びます。`args` は名前より後ろの文字列です。名前は `a-z 0-9 _ -`。
組み込みのコマンドは置き換えられません (エラー)。ヘルプに載ります。

### イベント

```lua
mcsrv.on(event, function(e) ... end)
```

| event | `e` | いつ |
| --- | --- | --- |
| `ready` | | 読み込み (再読み込み) の直後 |
| `server_start` / `server_stop` | | 起動状態が変わったとき |
| `log_line` | `{line}` | ログに 1 行増えたとき (色などの制御文字は除く) |
| `player_join` / `player_leave` | `{name}` | 参加・退出 |
| `chat` | `{name, message}` | チャット |
| `tab_change` | `{tab}` | タブを切り替えたとき (アドオンのタブは `名前:id`) |
| `quit` | | 終了するとき (ここで始めた HTTP や exec は待ちません) |

ログのイベントは、どのタブを開いていても、子プロセス・外部起動・systemd のどのサーバーでも届きます。
このTUIが起動したサーバーは標準出力を、それ以外は `logs/latest.log` を読みます。
起動する前からあった行は届きません。参加・退出・チャットは Vanilla / Paper の行の形式から読み取ります。
チャット本文に「joined the game」と書いても参加にはなりません (ただしプラグインがログに自由な形式で
書き出す行までは判別できません)。

### タイマー

```lua
local h = mcsrv.every(seconds, fn)
local h = mcsrv.after(seconds, fn)
h:cancel()
```

最小 1 秒。精度は約 0.5 秒です。

### 画面

```lua
local tab = mcsrv.ui.tab({ id = "main", title = "名前", hint = "下部の説明",
  render = function(ctx) return rows end,   -- ctx.width, ctx.height
  on_key = function(key, ctx) end })        -- "r" "<CR>" "<C-d>" など
tab:refresh()
tab:select(3)   -- 3 行目を選ぶ
```

`render` の戻り値は行の配列です。各行は文字列か、`{ {"文字", fg = "green", bold = true}, ... }` です。
`render` はタブを開いたとき、大きさが変わったとき、`refresh()` のときだけ呼びます。
移動 (`j` `k` `Ctrl-d` など)、検索 (`/` `n` `N`)、`gg` `G` は mcsrv-tui が処理し、それ以外のキーが `on_key` に届きます。
制御文字やエスケープ列は取り除きます。

`on_key` の 2 つ目の引数は `{ row, count }` です。
`row` は反転表示されている行の番号 (`render` が返した行を 1 から数えたもの。`\n` を含む文字列は行ごとに分けて数えます。行がなければ nil)、
`count` はキーの前に打った数字です (なければ nil)。選択行は `refresh()` をまたいで同じ番号のままです。

タブの行が画面の幅より長いときは自動で折り返して表示します。`row` は折り返す前の行の番号のままです。

```lua
mcsrv.ui.popup(lines, { title = "題" })
mcsrv.ui.confirm("消しますか?", function(yes) end)   -- 出た直後 (0.5 秒) のキーは誤操作を防ぐため無視します
mcsrv.ui.input("名前", function(text) end)   -- Esc で取り消すと nil
```

確認と入力は、他の入力中はそれが終わってから表示します。

```lua
mcsrv.ui.edit(path, { line = 12 }, function(ok, err) end)   -- opts と fn は省略可
```

コンフィグ タブと同じ方法 (`$VISUAL` / `$EDITOR`) でエディタを開き、閉じたら `fn` を呼びます。`path` は絶対パスです。
行番号は `vi` `vim` `nvim` `nano` `emacs` (`+N`) と `hx` (`path:N`) にだけ渡します。
コマンド・キー・確認・入力の中からだけ呼べます (イベントやタイマーからはエラー)。
入力中やポップアップ・確認の表示中は開かず、`fn(false, 理由)` になります。

### ファイル

```lua
local list, truncated = mcsrv.fs.list(dir, { recursive = true })  -- 失敗は nil, err
-- { { name, path, dir, link, size, mtime }, ... }   path は dir からの相対 ("/" 区切り)
local ok, err = mcsrv.fs.mkdir(dir)                                -- 親フォルダもまとめて作る
```

`dir` は絶対パスです。パス順に並べます。シンボリックリンクはたどりません (`link = true` で 1 件として出ます)。
5000 件・深さ 16 で打ち切り、そのときは 2 つ目の戻り値 (と `list.truncated`) が true になります。

### サーバーの情報 (読み取り専用)

```lua
mcsrv.server.info()     -- { dir, type, mc_version, port, running }
mcsrv.server.mods()     -- { { name, version, file, enabled, update }, ... }
mcsrv.server.plugins()  -- 同じ形
```

呼んだ時点の写しです。`update` は更新があるときの新しいバージョンです。
mods フォルダだけを開いたときは `info()` は nil、一覧は空です。
RCON のパスワード、CurseForge のキー、mclo.gs のトークンはこの API からは渡しません。

### HTTP

```lua
mcsrv.http.get(url, function(r) end)
mcsrv.http.request({ method = "POST", url = url, headers = { ["content-type"] = "application/json" },
  body = "{}" }, function(r) end)
-- r = { ok, status, body, error }
```

非同期です。タイムアウト 10 秒、本文は 1 MiB まで、`http` / `https` のみ。
`ok` は 2xx のとき true。`--offline` のときは送らずにエラーの結果を返します。

### 外部プログラム

```lua
mcsrv.exec({ "uname", "-a" }, function(r) end)  -- r = { ok, code, stdout, stderr, error }
```

非同期で、シェルは使いません。標準入力は空、60 秒で打ち切り、出力は各 64 KiB まで。
作業フォルダはアドオンのフォルダです。終了時には止めます。

### 保存

```lua
mcsrv.store.set("key", { count = 1 })
local v = mcsrv.store.get("key")
```

アドオンごとの JSON を状態フォルダ (`~/.local/state/mcsrv-tui/addons-data/<名前>.json`) に保存します。
保存できるのは nil・真偽値・数値・文字列・表です。1 MiB まで。`set(key, nil)` で消します。

## 制限

- 読み込みとコールバックは 1 回約 200 ms で打ち切ります。`os.execute` や `io.popen` のように
  C の中で待つ処理は打ち切れず画面が止まるので、`mcsrv.exec` を使ってください。
- 同じアドオンのコールバックが 5 回続けて失敗すると、そのセッションでは無効になります。
- イベント・タイマー・非同期の結果・`render` の中からの `mcsrv.send` は、アドオンごとに 10 秒で 10 件までです。
  超えた分は捨てて `:messages` に報告します。
- http / exec / 確認 / 入力で同時に待てるのは 8 件までです。
- 再読み込みや無効化の前に始めた処理の結果は捨てます。
