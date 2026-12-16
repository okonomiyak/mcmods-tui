#!/usr/bin/env bash
# 手元のチェックアウトをビルドして、開発用のコマンドとして登録する。
#
#   scripts/dev-install.sh              # mcsrv-tui-dev を ~/.local/bin に登録
#   scripts/dev-install.sh --name mcsrv-tui
#   scripts/dev-install.sh --uninstall
#
# 既定ではビルド結果へのシンボリックリンクを置くので、以後は `cargo build --release`
# (またはこのスクリプトの再実行) だけで登録したコマンドも新しくなる。
set -euo pipefail

name="mcsrv-tui-dev"
bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
profile="release"
mode="link"
add_path="ask"
uninstall=0

usage() {
	cat <<'EOF'
使い方: scripts/dev-install.sh [オプション]

手元のチェックアウトをビルドし、開発用のコマンドとして登録します。

オプション:
  --name NAME      登録するコマンド名 (既定: mcsrv-tui-dev。リリース版の mcsrv-tui と共存できる)
  --bin-dir DIR    置き場所 (既定: $XDG_BIN_HOME または ~/.local/bin)
  --debug          デバッグビルドを登録する (ビルドが速い)
  --copy           シンボリックリンクではなくコピーを置く (cargo clean しても消えない)
  --add-path       置き場所が PATH に無ければ、確認せずにシェルの設定ファイルへ追記する
  --no-add-path    PATH の設定ファイルには触らない (方法だけ表示)
  --uninstall      登録したコマンドを消す (--name / --bin-dir と組み合わせ可)
  -h, --help       このヘルプ
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
	--name) name="${2:?--name に名前を指定してください}"; shift 2 ;;
	--name=*) name="${1#*=}"; shift ;;
	--bin-dir) bin_dir="${2:?--bin-dir に場所を指定してください}"; shift 2 ;;
	--bin-dir=*) bin_dir="${1#*=}"; shift ;;
	--debug) profile="debug"; shift ;;
	--copy) mode="copy"; shift ;;
	--add-path) add_path="yes"; shift ;;
	--no-add-path) add_path="no"; shift ;;
	--uninstall) uninstall=1; shift ;;
	-h | --help) usage; exit 0 ;;
	*) echo "不明なオプション: $1" >&2; usage >&2; exit 2 ;;
	esac
done

case "$name" in
"" | */*) echo "--name にはパスを含まない名前を指定してください: '$name'" >&2; exit 2 ;;
esac

info() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m警告:\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31mエラー:\033[0m %s\n' "$*" >&2; exit 1; }

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ -f "$repo/Cargo.toml" ] || die "リポジトリが見つかりません: $repo"
dest="$bin_dir/$name"

if [ "$uninstall" = 1 ]; then
	if [ -L "$dest" ] || [ -f "$dest" ]; then
		rm -f "$dest"
		info "削除しました: $dest"
	else
		info "登録されていません: $dest"
	fi
	exit 0
fi

# ---- Rust ----
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
	export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null 2>&1; then
	die "cargo が見つかりません。Rust を入れてから再実行してください:
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
fi
# edition 2024 なので 1.85 以上が必要
rustc_ver="$(rustc --version | awk '{print $2}')"
if [ "$(printf '%s\n1.85.0\n' "$rustc_ver" | sort -V | head -1)" != "1.85.0" ]; then
	die "Rust $rustc_ver は古すぎます (1.85 以上が必要)。'rustup update' で更新してください"
fi
if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1 && ! command -v clang >/dev/null 2>&1; then
	warn "C コンパイラが見つかりません (Lua と TLS のビルドに必要)。Debian/Ubuntu なら: sudo apt install build-essential"
fi

# ---- ビルド ----
cd "$repo"
rev="$(git rev-parse --short HEAD 2>/dev/null || echo '?')"
branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
dirty=""
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then dirty=" (未コミットの変更あり)"; fi
info "ビルドします: $branch @ $rev$dirty ($profile)"
if [ "$profile" = "release" ]; then
	cargo build --release --locked
else
	cargo build --locked
fi

target_dir="$(cargo metadata --format-version 1 --no-deps 2>/dev/null |
	sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
target_dir="${target_dir:-$repo/target}"
built="$target_dir/$profile/mcsrv-tui"
[ -x "$built" ] || die "ビルド結果が見つかりません: $built"

# ---- 登録 ----
mkdir -p "$bin_dir"
if [ -e "$dest" ] && [ ! -L "$dest" ] && [ "$mode" = "link" ]; then
	warn "$dest は通常のファイルなので置き換えます"
fi
rm -f "$dest"
if [ "$mode" = "link" ]; then
	ln -s "$built" "$dest"
	info "登録しました: $dest -> $built"
else
	install -m 755 "$built" "$dest"
	info "登録しました (コピー): $dest"
fi

# ---- PATH ----
case ":$PATH:" in
*":$bin_dir:"*) on_path=1 ;;
*) on_path=0 ;;
esac

if [ "$on_path" = 0 ]; then
	shell_name="$(basename "${SHELL:-sh}")"
	case "$shell_name" in
	zsh) rc="$HOME/.zshrc"; line="export PATH=\"$bin_dir:\$PATH\"" ;;
	bash) rc="$HOME/.bashrc"; line="export PATH=\"$bin_dir:\$PATH\"" ;;
	fish) rc="$HOME/.config/fish/config.fish"; line="fish_add_path \"$bin_dir\"" ;;
	*) rc="$HOME/.profile"; line="export PATH=\"$bin_dir:\$PATH\"" ;;
	esac
	if [ "$add_path" = "ask" ]; then
		if [ -t 0 ]; then
			printf '%s が PATH にありません。%s に追記しますか? [y/N] ' "$bin_dir" "$rc"
			read -r ans || ans=""
			case "$ans" in y | Y | yes) add_path="yes" ;; *) add_path="no" ;; esac
		else
			add_path="no"
		fi
	fi
	if [ "$add_path" = "yes" ]; then
		mkdir -p "$(dirname "$rc")"
		if [ -f "$rc" ] && grep -qF "$line" "$rc"; then
			info "$rc にはすでに書かれています"
		else
			printf '\n# mcsrv-tui (scripts/dev-install.sh)\n%s\n' "$line" >>"$rc"
			info "$rc に追記しました。新しいシェルを開くか、次を実行してください: source $rc"
		fi
	else
		warn "$bin_dir が PATH にありません。シェルの設定 ($rc) に次の行を足してください:
    $line"
	fi
fi

echo
info "完了: '$name --help' で確認できます"
if [ "$mode" = "link" ]; then
	echo "    以後は 'cargo build --release' するだけで $name も新しくなります"
	echo "    (cargo clean するとリンク先が消えるので、そのときはこのスクリプトを再実行)"
fi
extra=""; [ "$name" = "mcsrv-tui-dev" ] || extra=" --name $name"
echo "    削除: scripts/dev-install.sh --uninstall$extra"
