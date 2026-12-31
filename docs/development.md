# 開発とリリース

[← ドキュメント一覧](README.md)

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
