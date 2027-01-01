# インストール

[← ドキュメント一覧](README.md)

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
