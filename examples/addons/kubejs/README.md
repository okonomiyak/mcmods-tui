# kubejs アドオン

KubeJS のスクリプトを mcsrv-tui から扱うアドオンです。
一覧、エディタで開く、有効/無効の切り替え、再読込、ログのエラー表示ができます。

## 入れ方

このフォルダ (`kubejs/`) を、設定フォルダの `addons/` にコピーします。

```sh
cp -r examples/addons/kubejs ~/.config/mcsrv-tui/addons/
```

Windows は `%APPDATA%\mcsrv-tui\addons\kubejs` です。
起動するか `:addon reload` すると、最後に `KubeJS` タブが増えます。
このアドオンには `mcsrv.fs` と `mcsrv.ui.edit` がある版の mcsrv-tui が必要です。

## 画面

- KubeJS と Minecraft のバージョン、ログの種類ごとのエラー・警告の数
- `startup_scripts` / `server_scripts` / `client_scripts` のスクリプト (読み込み順)。
  priority、状態 (有効 / 無効 / ignored / packmode / requires)、そのファイルのエラー数
- 最近のエラーと警告 (ファイル名と行)

## キー

| キー | 内容 |
| --- | --- |
| `Enter` / `e` | スクリプトをエディタで開く (エラーの行ではその行へ) |
| `x` | 有効/無効の切り替え (`foo.js` と `foo.js.disabled` の名前を変えます。中身は変えません) |
| `r` | サーバースクリプトを再読込 |
| `R` | `/reload` (確認あり。レシピ・タグ・ルートテーブルまで反映) |
| `E` | 次のエラー行へ |
| `a` | 新しいスクリプトを作る (`server my_recipes` のように入力) |

移動 (`j` `k` `gg` `G`) と検索 (`/` `n` `N`) はいつも通りです。

## コマンド

| コマンド | 内容 |
| --- | --- |
| `:kjs` | タブを開く |
| `:kjs reload [server\|startup\|all]` | 再読込 (省略は server) |
| `:kjs errors` | エラーと警告の一覧 |
| `:kjs new <server\|startup\|client> <名前>` | ひな形を作って開く (`sub/name` も可。上書きはしません) |
| `:kjs log [server\|startup\|client]` | ログの末尾 (新しい順) |

再読込のあと数秒でログを読み直して、結果を通知します。
サーバーの稼働中はログを 3 秒ごとに確かめ、エラー・警告の数が変わったら通知します。

## 対応バージョン

| KubeJS | ログ | 再読込コマンド | ひな形 |
| --- | --- | --- | --- |
| 1802 (1.18.2) 以前 | `logs/kubejs/*.txt` | `kubejs reload server_scripts` | `onEvent(...)` |
| 1902 / 2001 (6.x) | `*.log` | `kubejs reload server_scripts` | `ServerEvents...` |
| 2101 以降 (7.x, 8.x) | `*.log` | `kubejs reload server-scripts` | `ServerEvents...` |

バージョンは mods フォルダの KubeJS の jar から調べ、分からなければ Minecraft のバージョンで決めます。

## 制限

- startup スクリプトで登録した内容は、サーバーを再起動するまで反映されません。
- クライアントスクリプトはサーバーから再読込できません。
- `/kubejs errors` はプレイヤーが必要なので使わず、ログファイルを読みます。
- 再読込にはサーバーが稼働中で、コマンドを送れること (このTUIから起動、FIFO、RCON のいずれか) が必要です。
- ログは末尾の 2 MiB だけを読みます。行が非常に多いときは、時間内に読めた分だけを数えます。
- スクリプトのヘッダー (`// priority:` など) は先頭の 8 KiB だけを読みます。
- ファイルの一覧は 1 フォルダあたり 5000 件までです。
- `packmode` と `requires` は書かれている値を表示するだけで、条件を満たすかは判定しません。
