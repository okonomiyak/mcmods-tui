//! キーの表記 (Vim 風)・アクション表・キーマップ・キー列エンジン。
//!
//! 設計: キーは「文脈 (context)」ごとの表でアクション名に解決される。実際の処理は
//! 既存のハンドラが持っているので、アクションは「既定のキー (canon)」に変換して
//! ハンドラへ渡す (`Shell::run_action`)。既定の表は従来のキー割り当てと一致する。

use std::collections::HashMap;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

// ---------------------------------------------------------------- キー

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Key {
    pub fn new(code: KeyCode, mods: KeyModifiers) -> Self {
        Self { code, mods }.normalized()
    }

    pub fn plain(c: char) -> Self {
        Self::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// 大文字・Shift-Tab の表現を 1 通りにそろえる。
    fn normalized(mut self) -> Self {
        self.mods &= KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT;
        match self.code {
            KeyCode::Char(c) => {
                if self.mods.contains(KeyModifiers::CONTROL) {
                    self.code = KeyCode::Char(c.to_ascii_lowercase());
                    self.mods.remove(KeyModifiers::SHIFT);
                } else if self.mods.contains(KeyModifiers::SHIFT) {
                    self.code = KeyCode::Char(c.to_ascii_uppercase());
                    self.mods.remove(KeyModifiers::SHIFT);
                }
            }
            KeyCode::BackTab => self.mods.remove(KeyModifiers::SHIFT),
            KeyCode::Tab if self.mods.contains(KeyModifiers::SHIFT) => {
                self.code = KeyCode::BackTab;
                self.mods.remove(KeyModifiers::SHIFT);
            }
            _ => {}
        }
        self
    }

    pub fn from_event(e: KeyEvent) -> Self {
        Self::new(e.code, e.modifiers)
    }

    pub fn to_event(self) -> KeyEvent {
        let mut mods = self.mods;
        if let KeyCode::Char(c) = self.code
            && c.is_ascii_uppercase()
            && !mods.contains(KeyModifiers::CONTROL)
        {
            mods |= KeyModifiers::SHIFT;
        }
        if self.code == KeyCode::BackTab {
            mods |= KeyModifiers::SHIFT;
        }
        KeyEvent::new(self.code, mods)
    }

    pub fn is_plain_char(&self) -> bool {
        matches!(self.code, KeyCode::Char(_)) && self.mods.is_empty()
    }

    /// Vim 表記 (`<C-d>` など)。
    pub fn notation(&self) -> String {
        let name = match self.code {
            KeyCode::Char(' ') => Some("Space".to_string()),
            KeyCode::Char('<') => Some("lt".to_string()),
            KeyCode::Char('\\') if !self.mods.is_empty() => None,
            KeyCode::Char(_) => None,
            KeyCode::Enter => Some("CR".into()),
            KeyCode::Esc => Some("Esc".into()),
            KeyCode::Tab => Some("Tab".into()),
            KeyCode::BackTab => Some("S-Tab".into()),
            KeyCode::Backspace => Some("BS".into()),
            KeyCode::Delete => Some("Del".into()),
            KeyCode::Insert => Some("Insert".into()),
            KeyCode::Up => Some("Up".into()),
            KeyCode::Down => Some("Down".into()),
            KeyCode::Left => Some("Left".into()),
            KeyCode::Right => Some("Right".into()),
            KeyCode::Home => Some("Home".into()),
            KeyCode::End => Some("End".into()),
            KeyCode::PageUp => Some("PageUp".into()),
            KeyCode::PageDown => Some("PageDown".into()),
            KeyCode::F(n) => Some(format!("F{n}")),
            _ => Some("?".into()),
        };
        let mut pre = String::new();
        if self.mods.contains(KeyModifiers::CONTROL) {
            pre.push_str("C-");
        }
        if self.mods.contains(KeyModifiers::ALT) {
            pre.push_str("A-");
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            pre.push_str("S-");
        }
        match (name, self.code) {
            (None, KeyCode::Char(c)) if pre.is_empty() => c.to_string(),
            (None, KeyCode::Char(c)) => format!("<{pre}{c}>"),
            (Some(n), _) if pre.is_empty() && !matches!(self.code, KeyCode::BackTab) => {
                format!("<{n}>")
            }
            (Some(n), _) => format!("<{pre}{n}>"),
            _ => "?".into(),
        }
    }

    /// 画面表示用 (ヒント・ヘルプ): `Space` `Enter` `Ctrl-d` など。
    pub fn display(&self) -> String {
        let base = match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::BackTab => "Shift-Tab".into(),
            KeyCode::Backspace => "BS".into(),
            KeyCode::Delete => "Del".into(),
            KeyCode::Insert => "Ins".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::PageUp => "PageUp".into(),
            KeyCode::PageDown => "PageDown".into(),
            KeyCode::F(n) => format!("F{n}"),
            _ => "?".into(),
        };
        let mut pre = String::new();
        if self.mods.contains(KeyModifiers::CONTROL) {
            pre.push_str("Ctrl-");
        }
        if self.mods.contains(KeyModifiers::ALT) {
            pre.push_str("Alt-");
        }
        format!("{pre}{base}")
    }
}

/// キー列の画面表示: 通常の文字だけなら続けて (`gg`)、そうでなければ空白で区切る。
pub fn display_seq(seq: &[Key]) -> String {
    let all_plain = seq
        .iter()
        .all(|k| k.is_plain_char() && k.code != KeyCode::Char(' '));
    let parts: Vec<String> = seq.iter().map(|k| k.display()).collect();
    parts.join(if all_plain { "" } else { " " })
}

pub fn notation_seq(seq: &[Key]) -> String {
    seq.iter().map(|k| k.notation()).collect()
}

/// Vim 表記のキー列を読む。`leader` は `<leader>` の展開先。
pub fn parse_seq(s: &str, leader: Key) -> Result<Vec<Key>, String> {
    if s.is_empty() {
        return Err(crate::t!("keymap.err.empty"));
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '<'
            && let Some(rel) = chars[i + 1..].iter().position(|&x| x == '>')
            && rel > 0
        {
            let inner: String = chars[i + 1..i + 1 + rel].iter().collect();
            out.push(
                parse_special(&inner, leader)
                    .map_err(|e| crate::t!("keymap.err.key_in", e = e, inner = inner, s = s))?,
            );
            i += rel + 2;
            continue;
        }
        if c.is_control() {
            return Err(crate::t!("keymap.err.control", s = s));
        }
        out.push(Key::plain(c));
        i += 1;
    }
    Ok(out)
}

fn parse_special(inner: &str, leader: Key) -> Result<Key, String> {
    let mut mods = KeyModifiers::NONE;
    let mut rest = inner;
    loop {
        let lower = rest.to_ascii_lowercase();
        if lower.len() > 2 && lower.as_bytes()[1] == b'-' && rest.is_char_boundary(2) {
            match lower.as_bytes()[0] {
                b'c' => mods |= KeyModifiers::CONTROL,
                b'a' | b'm' => mods |= KeyModifiers::ALT,
                b's' => mods |= KeyModifiers::SHIFT,
                _ => break,
            }
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let lower = rest.to_ascii_lowercase();
    let code = match lower.as_str() {
        "leader" => {
            return Ok(Key::new(leader.code, leader.mods | mods));
        }
        "space" => KeyCode::Char(' '),
        "cr" | "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "bs" | "backspace" => KeyCode::Backspace,
        "del" | "delete" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "lt" => KeyCode::Char('<'),
        "bar" => KeyCode::Char('|'),
        "bslash" => KeyCode::Char('\\'),
        l if l.starts_with('f') && l.len() > 1 && l[1..].chars().all(|c| c.is_ascii_digit()) => {
            let n: u8 = l[1..].parse().map_err(|_| crate::t!("keymap.err.fkey"))?;
            if !(1..=12).contains(&n) {
                return Err(crate::t!("keymap.err.fkey_range"));
            }
            KeyCode::F(n)
        }
        _ if rest.chars().count() == 1 && !mods.is_empty() => {
            KeyCode::Char(rest.chars().next().unwrap_or(' '))
        }
        _ => return Err(crate::t!("keymap.err.unknown_key")),
    };
    Ok(Key::new(code, mods))
}

// ---------------------------------------------------------------- アクション表

pub struct ActionDef {
    pub ctx: &'static str,
    pub name: &'static str,
    /// 既定のキー (先頭が代表。ヒントに出る)。
    pub keys: &'static [&'static str],
    /// 既存のハンドラへ渡すキー列 (空なら `keys[0]`)。
    pub canon: &'static str,
    pub ja: &'static str,
    pub en: &'static str,
}

const fn a(
    ctx: &'static str,
    name: &'static str,
    keys: &'static [&'static str],
    ja: &'static str,
    en: &'static str,
) -> ActionDef {
    ActionDef {
        ctx,
        name,
        keys,
        canon: "",
        ja,
        en,
    }
}

/// 文脈の一覧 (表示順)。
pub const CONTEXTS: &[&str] = &[
    "global",
    "normal",
    "visual",
    "overview",
    "mods",
    "plugins",
    "settings",
    "logs",
    "worlds",
    "players",
    "config",
    "config.viewer",
    "server",
    "modrinth",
    "modrinth.detail",
];

pub const ACTIONS: &[ActionDef] = &[
    // global
    a(
        "global",
        "tab.next",
        &["gt", "<Tab>"],
        "次のタブ (3gt で 3 番目へ)",
        "Next tab (3gt goes to tab 3)",
    ),
    a(
        "global",
        "tab.prev",
        &["gT", "<S-Tab>"],
        "前のタブ",
        "Previous tab",
    ),
    a("global", "quit", &["q", "ZZ", "ZQ"], "終了", "Quit"),
    a("global", "help", &["<F1>"], "ヘルプ", "Help"),
    a(
        "global",
        "cancel",
        &["<Esc>"],
        "取消 / 入力中の数字・プレフィックスを破棄",
        "Cancel / discard pending count and prefix",
    ),
    a(
        "global",
        "interrupt",
        &["<C-c>"],
        "終了 (入力中は取消)",
        "Quit (cancel while typing)",
    ),
    a(
        "global",
        "cmdline",
        &[":"],
        "コマンドラインを開く",
        "Open the command line",
    ),
    // normal: 一覧の移動・検索
    a(
        "normal",
        "cursor.down",
        &["j", "<Down>"],
        "1 行下 (数字を前置: 5j)",
        "Down one line (5j)",
    ),
    a(
        "normal",
        "cursor.up",
        &["k", "<Up>"],
        "1 行上",
        "Up one line",
    ),
    a(
        "normal",
        "cursor.top",
        &["gg"],
        "先頭へ (3gg で 3 行目)",
        "Go to top (3gg goes to line 3)",
    ),
    a(
        "normal",
        "cursor.bottom",
        &["G"],
        "末尾へ (12G で 12 行目)",
        "Go to bottom (12G goes to line 12)",
    ),
    a(
        "normal",
        "cursor.first",
        &["<Home>"],
        "先頭へ",
        "Go to first line",
    ),
    a(
        "normal",
        "cursor.last",
        &["<End>"],
        "末尾へ",
        "Go to last line",
    ),
    a(
        "normal",
        "page.half_down",
        &["<C-d>"],
        "半ページ下",
        "Half page down",
    ),
    a(
        "normal",
        "page.half_up",
        &["<C-u>"],
        "半ページ上",
        "Half page up",
    ),
    a(
        "normal",
        "page.down",
        &["<C-f>", "<PageDown>"],
        "1 ページ下",
        "Page down",
    ),
    a(
        "normal",
        "page.up",
        &["<C-b>", "<PageUp>"],
        "1 ページ上",
        "Page up",
    ),
    a(
        "normal",
        "search.forward",
        &["/"],
        "前方検索",
        "Search forward",
    ),
    a(
        "normal",
        "search.backward",
        &["?"],
        "後方検索 (検索できない画面ではヘルプ)",
        "Search backward (help where search is unavailable)",
    ),
    a("normal", "search.next", &["n"], "次の一致", "Next match"),
    a(
        "normal",
        "search.prev",
        &["N"],
        "前の一致",
        "Previous match",
    ),
    a("normal", "undo", &["u"], "元に戻す", "Undo"),
    a("normal", "redo", &["<C-r>"], "やり直す", "Redo"),
    // visual
    a(
        "visual",
        "visual.delete",
        &["d"],
        "選択範囲を削除",
        "Delete the selection",
    ),
    // overview
    a("overview", "overview.reload", &["r"], "再読込", "Reload"),
    a(
        "overview",
        "overview.ping",
        &["P"],
        "外部からの疎通確認",
        "Check reachability from outside",
    ),
    // mods / plugins
    a(
        "mods",
        "screen.top",
        &["H"],
        "画面の上へ",
        "Top of the screen",
    ),
    a(
        "mods",
        "screen.middle",
        &["M"],
        "画面の中央へ",
        "Middle of the screen",
    ),
    a(
        "mods",
        "screen.bottom",
        &["L"],
        "画面の下へ",
        "Bottom of the screen",
    ),
    a(
        "mods",
        "mods.toggle",
        &["<Space>", "<CR>"],
        "有効/無効を切り替え (範囲選択中は一括)",
        "Enable/disable (the whole selection in visual mode)",
    ),
    a(
        "mods",
        "visual.toggle",
        &["V", "v"],
        "範囲選択の開始/終了",
        "Start/end visual selection",
    ),
    a(
        "mods",
        "mods.update",
        &["U"],
        "更新を適用 (選択行・範囲)",
        "Apply updates (current row / selection)",
    ),
    a(
        "mods",
        "mods.filter_cycle",
        &["F"],
        "絞込を切り替え",
        "Cycle the filter",
    ),
    a(
        "mods",
        "mods.sort_cycle",
        &["s"],
        "並び順を切り替え",
        "Cycle the sort order",
    ),
    a(
        "mods",
        "mods.preview",
        &["i"],
        "プレビュー欄の表示/非表示",
        "Toggle the preview pane",
    ),
    a(
        "mods",
        "mods.reload",
        &["r"],
        "再読込 (更新チェックも再実行)",
        "Reload (and re-check updates)",
    ),
    a(
        "mods",
        "mods.delete",
        &["dd"],
        "削除 ({n}dd で複数。確認あり)",
        "Delete ({n}dd for several; asks first)",
    ),
    // settings
    a(
        "settings",
        "settings.toggle_bool",
        &["<Space>"],
        "真偽値を切り替え (選択式は次の候補)",
        "Toggle a boolean (next choice for enums)",
    ),
    a(
        "settings",
        "settings.edit",
        &["<CR>", "c"],
        "値を編集",
        "Edit the value",
    ),
    // logs
    a(
        "logs",
        "logs.filter_cycle",
        &["f"],
        "絞込を切り替え (ALL → WARN以上 → ERROR)",
        "Cycle the filter (ALL / WARN+ / ERROR)",
    ),
    a(
        "logs",
        "logs.open",
        &["o"],
        "ファイル選択",
        "Pick a log file",
    ),
    a("logs", "logs.reload", &["r"], "読み直す", "Reload"),
    a(
        "logs",
        "logs.upload",
        &["U"],
        "表示中のログを mclo.gs にアップロード (確認あり)",
        "Upload the shown log to mclo.gs (asks first)",
    ),
    a(
        "logs",
        "scroll.left",
        &["zh"],
        "横スクロール (左)",
        "Scroll left",
    ),
    a(
        "logs",
        "scroll.right",
        &["zl"],
        "横スクロール (右)",
        "Scroll right",
    ),
    a(
        "logs",
        "scroll.left_cols",
        &["<Left>"],
        "左へ 8 桁スクロール",
        "Scroll left by 8 columns",
    ),
    a(
        "logs",
        "scroll.right_cols",
        &["<Right>"],
        "右へ 8 桁スクロール",
        "Scroll right by 8 columns",
    ),
    a(
        "logs",
        "scroll.reset",
        &["0"],
        "横スクロールを戻す",
        "Reset horizontal scroll",
    ),
    // worlds
    a(
        "worlds",
        "worlds.section_prev",
        &["["],
        "前のセクション",
        "Previous section",
    ),
    a(
        "worlds",
        "worlds.section_next",
        &["]"],
        "次のセクション",
        "Next section",
    ),
    a(
        "worlds",
        "worlds.backup",
        &["b"],
        "ワールドのバックアップを作成",
        "Back up the world",
    ),
    a("worlds", "worlds.reload", &["r"], "再読込", "Reload"),
    a(
        "worlds",
        "worlds.restore",
        &["R"],
        "(バックアップ欄) 選んだバックアップで復元",
        "(Backups) restore the selected backup",
    ),
    a(
        "worlds",
        "worlds.delete_backup",
        &["dd"],
        "(バックアップ欄) バックアップを削除 (確認あり)",
        "(Backups) delete the backup (asks first)",
    ),
    a(
        "worlds",
        "worlds.toggle_pack",
        &["<Space>"],
        "(データパック欄) 有効/無効",
        "(Datapacks) enable/disable",
    ),
    // players
    a(
        "players",
        "players.list_prev",
        &["["],
        "前のリスト",
        "Previous list",
    ),
    a(
        "players",
        "players.list_next",
        &["]"],
        "次のリスト (ホワイトリスト / OP / BAN / IP BAN)",
        "Next list (whitelist / ops / bans / IP bans)",
    ),
    a("players", "players.add", &["a"], "追加", "Add"),
    a(
        "players",
        "players.reload",
        &["r"],
        "ファイルを読み直す",
        "Reload the file",
    ),
    a(
        "players",
        "players.op_level",
        &["<CR>"],
        "(OP) 権限レベルを切り替え",
        "(Ops) cycle the permission level",
    ),
    a(
        "players",
        "players.bypass",
        &["p"],
        "(OP) bypassesPlayerLimit を切り替え",
        "(Ops) toggle bypassesPlayerLimit",
    ),
    a(
        "players",
        "players.delete",
        &["dd"],
        "削除 (確認あり)",
        "Delete (asks first)",
    ),
    // config
    a(
        "config",
        "config.open",
        &["l", "<Right>"],
        "フォルダを開く / ファイルを表示",
        "Open the folder / show the file",
    ),
    a(
        "config",
        "config.enter",
        &["<CR>"],
        "開く (ファイルならビューアへ移動)",
        "Open (move to the viewer for files)",
    ),
    a(
        "config",
        "config.parent",
        &["h", "<Left>"],
        "閉じる / 親へ",
        "Close / go to the parent",
    ),
    a(
        "config",
        "config.edit",
        &["e"],
        "外部エディタで開く",
        "Open in the external editor",
    ),
    a("config", "config.reload", &["r"], "再読込", "Reload"),
    a(
        "config",
        "config.win_left",
        &["<C-w>h"],
        "ツリーへ移動",
        "Focus the tree",
    ),
    a(
        "config",
        "config.win_right",
        &["<C-w>l"],
        "ビューアへ移動",
        "Focus the viewer",
    ),
    a(
        "config",
        "config.win_next",
        &["<C-w>w"],
        "ツリー/ビューアを切り替え",
        "Switch tree/viewer",
    ),
    a(
        "config.viewer",
        "scroll.left",
        &["zh"],
        "横スクロール (左)",
        "Scroll left",
    ),
    a(
        "config.viewer",
        "scroll.right",
        &["zl"],
        "横スクロール (右)",
        "Scroll right",
    ),
    a(
        "config.viewer",
        "scroll.left_cols",
        &["<Left>"],
        "左へ 8 桁スクロール",
        "Scroll left by 8 columns",
    ),
    a(
        "config.viewer",
        "scroll.right_cols",
        &["<Right>"],
        "右へ 8 桁スクロール",
        "Scroll right by 8 columns",
    ),
    a(
        "config.viewer",
        "scroll.reset",
        &["0"],
        "横スクロールを戻す",
        "Reset horizontal scroll",
    ),
    // server
    a("server", "server.start", &["S"], "起動", "Start the server"),
    a(
        "server",
        "server.stop",
        &["X"],
        "停止 (確認あり)",
        "Stop the server (asks first)",
    ),
    a(
        "server",
        "server.input",
        &["i"],
        "コマンド入力",
        "Type a console command",
    ),
    a(
        "server",
        "logs.upload",
        &["U"],
        "コンソールの内容を mclo.gs にアップロード (確認あり)",
        "Upload the console output to mclo.gs (asks first)",
    ),
    a(
        "server",
        "scroll.left",
        &["zh"],
        "横スクロール (左)",
        "Scroll left",
    ),
    a(
        "server",
        "scroll.right",
        &["zl"],
        "横スクロール (右)",
        "Scroll right",
    ),
    a(
        "server",
        "scroll.left_cols",
        &["<Left>"],
        "左へ 8 桁スクロール",
        "Scroll left by 8 columns",
    ),
    a(
        "server",
        "scroll.right_cols",
        &["<Right>"],
        "右へ 8 桁スクロール",
        "Scroll right by 8 columns",
    ),
    a(
        "server",
        "scroll.reset",
        &["0"],
        "横スクロールを戻す",
        "Reset horizontal scroll",
    ),
    a(
        "logs",
        "wrap.toggle",
        &["w"],
        "長い行の折り返しを切り替え",
        "Toggle line wrapping",
    ),
    a(
        "logs",
        "scroll.line_down",
        &["<C-e>"],
        "1 行下へ (長い行は行の中を進む)",
        "Down one row (inside a long line first)",
    ),
    a(
        "logs",
        "scroll.line_up",
        &["<C-y>"],
        "1 行上へ",
        "Up one row",
    ),
    a(
        "server",
        "wrap.toggle",
        &["w"],
        "長い行の折り返しを切り替え",
        "Toggle line wrapping",
    ),
    a(
        "server",
        "scroll.line_down",
        &["<C-e>"],
        "1 行下へ (長い行は行の中を進む)",
        "Down one row (inside a long line first)",
    ),
    a(
        "server",
        "scroll.line_up",
        &["<C-y>"],
        "1 行上へ",
        "Up one row",
    ),
    // modrinth
    a(
        "mods",
        "mods.modrinth",
        &["gm"],
        "Modrinth のページへ (識別できなければ名前で検索)",
        "Go to Modrinth (search by name if unidentified)",
    ),
    a(
        "modrinth",
        "modrinth.install",
        &["I"],
        "導入 (一覧: 最新の対応版 / 詳細: 選択中のバージョン)",
        "Install (list: newest compatible / detail: the selected version)",
    ),
    a(
        "modrinth.detail",
        "modrinth.next_version",
        &["]"],
        "次のバージョンを選ぶ",
        "Select the next version",
    ),
    a(
        "modrinth.detail",
        "modrinth.prev_version",
        &["["],
        "前のバージョンを選ぶ",
        "Select the previous version",
    ),
    a(
        "modrinth",
        "modrinth.search",
        &["i"],
        "検索語を入力 (Enter で検索)",
        "Edit the query (Enter searches)",
    ),
    a(
        "modrinth",
        "modrinth.open",
        &["<CR>"],
        "詳細を開く",
        "Open the details",
    ),
    a(
        "modrinth",
        "modrinth.filter",
        &["F"],
        "対応のみ / すべて",
        "Compatible only / all",
    ),
    a(
        "modrinth",
        "modrinth.sort",
        &["s"],
        "並び順を切り替え",
        "Cycle the sort order",
    ),
    a(
        "modrinth",
        "modrinth.type",
        &["t"],
        "MOD / プラグインを切り替え",
        "Toggle mods / plugins",
    ),
    a("modrinth", "modrinth.reload", &["r"], "読み直す", "Reload"),
    a(
        "modrinth",
        "modrinth.browser",
        &["o"],
        "プロジェクトページをブラウザで開く",
        "Open the project page in the browser",
    ),
    a(
        "modrinth",
        "modrinth.copy",
        &["y"],
        "プロジェクトの URL をコピー",
        "Copy the project URL",
    ),
    a(
        "modrinth.detail",
        "modrinth.back",
        &["<Esc>", "h"],
        "結果の一覧へ戻る",
        "Back to the results",
    ),
];

pub fn action_def(name: &str) -> Option<&'static ActionDef> {
    ACTIONS.iter().find(|d| d.name == name)
}

pub fn is_context(c: &str) -> bool {
    CONTEXTS.contains(&c)
}

/// 人が読むためのアクション一覧 (`--list-actions` と README 用)。
pub fn list_actions_text() -> String {
    let mut s = String::new();
    for ctx in CONTEXTS {
        s.push_str(&format!("[{ctx}]\n"));
        for d in ACTIONS.iter().filter(|d| d.ctx == *ctx) {
            s.push_str(&format!(
                "  {:<24} {:<22} {}\n",
                d.name,
                d.keys.join(" "),
                crate::i18n::action_desc(d)
            ));
        }
    }
    s
}

// ---------------------------------------------------------------- キーマップ

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Action(String),
    /// Lua の関数 (`Lua` 側の登録番号)。
    Lua(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keymap {
    maps: HashMap<String, Vec<(Vec<Key>, Target)>>,
    pub leader: Key,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Hit<'a> {
    None,
    /// より長い割り当ての途中。
    Prefix,
    Exact(&'a Target),
    /// 完全一致だが、より長い割り当てもある (次のキーで決まる)。
    Both(&'a Target),
}

impl Default for Keymap {
    fn default() -> Self {
        Self::defaults()
    }
}

impl Keymap {
    pub fn defaults() -> Self {
        let mut km = Keymap {
            maps: HashMap::new(),
            leader: Key::plain('\\'),
        };
        for d in ACTIONS {
            for k in d.keys {
                let seq = parse_seq(k, km.leader).expect("default key notation");
                km.maps
                    .entry(d.ctx.to_string())
                    .or_default()
                    .push((seq, Target::Action(d.name.to_string())));
            }
        }
        km
    }

    pub fn set_leader(&mut self, k: Key) {
        self.leader = k;
    }

    /// 割り当てる。同じキー列が既にあれば置き換え、なければ先頭に追加する。
    pub fn set(&mut self, ctx: &str, lhs: &str, target: Target) -> Result<(), String> {
        if !is_context(ctx) {
            return Err(crate::t!("keymap.err.context", ctx = ctx));
        }
        if let Target::Action(name) = &target
            && action_def(name).is_none()
        {
            return Err(crate::t!("keymap.err.action", name = name));
        }
        let seq = parse_seq(lhs, self.leader)?;
        let v = self.maps.entry(ctx.to_string()).or_default();
        if let Some(slot) = v.iter_mut().find(|(s, _)| *s == seq) {
            slot.1 = target;
        } else {
            v.insert(0, (seq, target));
        }
        Ok(())
    }

    pub fn del(&mut self, ctx: &str, lhs: &str) -> Result<bool, String> {
        if !is_context(ctx) {
            return Err(crate::t!("keymap.err.context", ctx = ctx));
        }
        let seq = parse_seq(lhs, self.leader)?;
        let v = self.maps.entry(ctx.to_string()).or_default();
        let before = v.len();
        v.retain(|(s, _)| *s != seq);
        Ok(v.len() != before)
    }

    pub fn get_exact(&self, ctx: &str, seq: &[Key]) -> Option<Target> {
        let v = self.maps.get(ctx)?;
        v.iter().find(|(s, _)| s == seq).map(|(_, t)| t.clone())
    }

    /// `seq` の割り当てを `target` (None は割り当て無し) に戻す。
    pub fn restore(&mut self, ctx: &str, seq: &[Key], target: Option<Target>) {
        let v = self.maps.entry(ctx.to_string()).or_default();
        v.retain(|(s, _)| s != seq);
        if let Some(t) = target {
            v.push((seq.to_vec(), t));
        }
    }

    pub fn list(&self, ctx: &str) -> Vec<(Vec<Key>, Target)> {
        self.maps.get(ctx).cloned().unwrap_or_default()
    }

    /// 文脈の連鎖 (先頭が優先) で `seq` を引く。最初に一致・途中一致した文脈が決める。
    pub fn lookup(&self, chain: &[&str], seq: &[Key]) -> Hit<'_> {
        for ctx in chain {
            let Some(v) = self.maps.get(*ctx) else {
                continue;
            };
            let exact = v.iter().find(|(s, _)| s.as_slice() == seq).map(|(_, t)| t);
            let prefix = v
                .iter()
                .any(|(s, _)| s.len() > seq.len() && s.starts_with(seq));
            match (exact, prefix) {
                (Some(t), true) => return Hit::Both(t),
                (Some(t), false) => return Hit::Exact(t),
                (None, true) => return Hit::Prefix,
                (None, false) => {}
            }
        }
        Hit::None
    }

    /// `action` の有効な割り当て (連鎖の順)。
    pub fn bindings(&self, chain: &[&str], action: &str) -> Vec<Vec<Key>> {
        let mut out: Vec<Vec<Key>> = Vec::new();
        for ctx in chain {
            if let Some(v) = self.maps.get(*ctx) {
                for (s, t) in v {
                    if matches!(t, Target::Action(n) if n == action)
                        && !out.contains(s)
                        && self.lookup(chain, s) != Hit::None
                        && self.resolves_to(chain, s, action)
                    {
                        out.push(s.clone());
                    }
                }
            }
        }
        out
    }

    fn resolves_to(&self, chain: &[&str], seq: &[Key], action: &str) -> bool {
        matches!(self.lookup(chain, seq),
            Hit::Exact(Target::Action(n)) | Hit::Both(Target::Action(n)) if n == action)
    }

    /// ヒント用: 先頭から最大 `n` 個を `/` でつなぐ。割り当てが無ければ空。
    pub fn hint_keys(&self, chain: &[&str], action: &str, n: usize) -> String {
        self.bindings(chain, action)
            .iter()
            .take(n)
            .map(|s| display_seq(s))
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// 既定の (canon) キー列。
pub fn canon_keys(name: &str) -> Vec<Key> {
    let Some(d) = action_def(name) else {
        return Vec::new();
    };
    let s = if d.canon.is_empty() {
        d.keys[0]
    } else {
        d.canon
    };
    parse_seq(s, Key::plain('\\')).unwrap_or_default()
}

// ---------------------------------------------------------------- キー列エンジン

#[derive(Debug, Default, Clone)]
pub struct KeyEngine {
    pub count: Option<usize>,
    pub pending: Vec<Key>,
}

impl KeyEngine {
    pub fn reset(&mut self) {
        self.count = None;
        self.pending.clear();
    }

    pub fn idle(&self) -> bool {
        self.count.is_none() && self.pending.is_empty()
    }

    /// 画面右下に出す入力途中の表示。
    pub fn showcmd(&self) -> String {
        let mut s = self.count.map(|c| c.to_string()).unwrap_or_default();
        for k in &self.pending {
            s.push_str(&k.notation());
        }
        s
    }
}

/// エンジンの 1 手の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// まだ決まらない (途中・カウント・取消)。
    Wait,
    /// 実行する。
    Run(Target, Option<usize>),
    /// 割り当てが無い (捨てた)。
    Unmapped,
}

impl KeyEngine {
    /// キーを 1 つ与える。`Both` の保留から外れたときは、保留していた割り当てを先に
    /// 実行して、新しいキーを最初からやり直す (戻り値は実行する順)。
    pub fn feed(&mut self, km: &Keymap, chain: &[&str], key: Key) -> Vec<Step> {
        if key.code == KeyCode::Esc && key.mods.is_empty() && !self.idle() {
            self.reset();
            return vec![Step::Wait];
        }
        if self.pending.is_empty()
            && let KeyCode::Char(c @ '0'..='9') = key.code
            && key.mods.is_empty()
            && (c != '0' || self.count.is_some())
        {
            let d = c.to_digit(10).unwrap_or(0) as usize;
            self.count = Some(
                self.count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(99_999_999),
            );
            return vec![Step::Wait];
        }
        let mut steps = Vec::new();
        let mut key = Some(key);
        // 保留中の完全一致 (Both) があれば、次のキーで外れたときに先に実行する
        while let Some(k) = key.take() {
            let mut seq = self.pending.clone();
            seq.push(k);
            match km.lookup(chain, &seq) {
                Hit::Exact(t) => {
                    let count = self.count.take();
                    self.pending.clear();
                    steps.push(Step::Run(t.clone(), count));
                }
                Hit::Prefix | Hit::Both(_) => {
                    self.pending = seq;
                    steps.push(Step::Wait);
                }
                Hit::None => {
                    if !self.pending.is_empty()
                        && let Hit::Both(t) = km.lookup(chain, &self.pending)
                    {
                        let t = t.clone();
                        let count = self.count.take();
                        self.pending.clear();
                        steps.push(Step::Run(t, count));
                        key = Some(k);
                        continue;
                    }
                    self.reset();
                    steps.push(Step::Unmapped);
                }
            }
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Vec<Key> {
        parse_seq(s, Key::plain('\\')).unwrap()
    }

    #[test]
    fn parses_vim_notation() {
        assert_eq!(p("a"), vec![Key::plain('a')]);
        assert_eq!(p("G"), vec![Key::plain('G')]);
        assert_eq!(p("gg").len(), 2);
        assert_eq!(
            p("<C-d>"),
            vec![Key::new(KeyCode::Char('d'), KeyModifiers::CONTROL)]
        );
        assert_eq!(
            p("<S-Tab>"),
            vec![Key::new(KeyCode::BackTab, KeyModifiers::NONE)]
        );
        assert_eq!(p("<Space>"), vec![Key::plain(' ')]);
        assert_eq!(
            p("<CR>"),
            vec![Key::new(KeyCode::Enter, KeyModifiers::NONE)]
        );
        assert_eq!(p("<F1>"), vec![Key::new(KeyCode::F(1), KeyModifiers::NONE)]);
        assert_eq!(p("<Up>"), vec![Key::new(KeyCode::Up, KeyModifiers::NONE)]);
        assert_eq!(p("<leader>x"), vec![Key::plain('\\'), Key::plain('x')]);
        assert_eq!(p("<C-w>h").len(), 2);
        assert_eq!(p("<S-a>"), vec![Key::plain('A')]);
        assert_eq!(p("<lt>"), vec![Key::plain('<')]);
        assert_eq!(p("<"), vec![Key::plain('<')]);
    }

    #[test]
    fn rejects_bad_notation() {
        for bad in ["", "<Foo>", "<C-Foo>", "<F13>", "<F0>", "\u{1}"] {
            assert!(parse_seq(bad, Key::plain('\\')).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn notation_round_trips() {
        for s in [
            "gg", "<C-d>", "<S-Tab>", "<Space>", "<CR>", "<F1>", "<Up>", "<C-w>h", "ZZ",
        ] {
            assert_eq!(notation_seq(&p(s)), s);
        }
    }

    #[test]
    fn event_round_trip_normalizes_shift() {
        let e = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(Key::from_event(e), Key::plain('G'));
        let e = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(Key::from_event(e).to_event().code, KeyCode::BackTab);
    }

    fn feed(e: &mut KeyEngine, km: &Keymap, chain: &[&str], s: &str) -> Vec<Step> {
        let mut out = Vec::new();
        for k in p(s) {
            out.extend(e.feed(km, chain, k));
        }
        out
    }

    fn act(s: &str, c: Option<usize>) -> Step {
        Step::Run(Target::Action(s.into()), c)
    }

    #[test]
    fn sequences_and_counts() {
        let km = Keymap::defaults();
        let chain = ["mods", "normal", "global"];
        let mut e = KeyEngine::default();
        assert_eq!(
            feed(&mut e, &km, &chain, "gg"),
            vec![Step::Wait, act("cursor.top", None)]
        );
        assert_eq!(
            feed(&mut e, &km, &chain, "12G").last(),
            Some(&act("cursor.bottom", Some(12)))
        );
        assert_eq!(
            feed(&mut e, &km, &chain, "3dd").last(),
            Some(&act("mods.delete", Some(3)))
        );
        assert_eq!(
            feed(&mut e, &km, &chain, "3gt").last(),
            Some(&act("tab.next", Some(3)))
        );
        // 0 は数字の途中ならカウント、先頭ならキー
        assert_eq!(
            feed(&mut e, &km, &chain, "10j").last(),
            Some(&act("cursor.down", Some(10)))
        );
        // pending は showcmd に出る
        feed(&mut e, &km, &chain, "2d");
        assert_eq!(e.showcmd(), "2d");
    }

    #[test]
    fn esc_cancels_and_unmapped_resets() {
        let km = Keymap::defaults();
        let chain = ["mods", "normal", "global"];
        let mut e = KeyEngine::default();
        feed(&mut e, &km, &chain, "3d");
        assert_eq!(
            e.feed(&km, &chain, Key::new(KeyCode::Esc, KeyModifiers::NONE)),
            vec![Step::Wait]
        );
        assert!(e.idle());
        assert_eq!(
            feed(&mut e, &km, &chain, "dx"),
            vec![Step::Wait, Step::Unmapped]
        );
        assert!(e.idle());
    }

    #[test]
    fn ambiguous_prefix_resolves_on_next_key() {
        let mut km = Keymap::defaults();
        km.set("normal", "g", Target::Action("mods.reload".into()))
            .unwrap();
        let chain = ["worlds", "normal", "global"];
        let mut e = KeyEngine::default();
        // g だけでは決まらない
        assert_eq!(feed(&mut e, &km, &chain, "g"), vec![Step::Wait]);
        // 続きが gg の一部なら gg
        assert_eq!(
            e.feed(&km, &chain, Key::plain('g')),
            vec![act("cursor.top", None)]
        );
        // 無関係なキーなら g を先に実行してから、そのキーを処理する
        feed(&mut e, &km, &chain, "g");
        assert_eq!(
            e.feed(&km, &chain, Key::plain('j')),
            vec![act("mods.reload", None), act("cursor.down", None)]
        );
    }

    #[test]
    fn remap_del_and_precedence() {
        let mut km = Keymap::defaults();
        let chain = ["worlds", "normal", "global"];
        // タブ固有 > normal > global
        km.set("global", "x", Target::Action("quit".into()))
            .unwrap();
        km.set("normal", "x", Target::Action("cursor.down".into()))
            .unwrap();
        km.set("worlds", "x", Target::Action("worlds.backup".into()))
            .unwrap();
        assert_eq!(
            km.lookup(&chain, &p("x")),
            Hit::Exact(&Target::Action("worlds.backup".into()))
        );
        km.del("worlds", "x").unwrap();
        assert_eq!(
            km.lookup(&chain, &p("x")),
            Hit::Exact(&Target::Action("cursor.down".into()))
        );
        km.del("normal", "x").unwrap();
        assert_eq!(
            km.lookup(&chain, &p("x")),
            Hit::Exact(&Target::Action("quit".into()))
        );
        // 既定の削除
        assert!(km.del("normal", "j").unwrap());
        assert_eq!(km.lookup(&["normal"], &p("j")), Hit::None);
        // 不正
        assert!(km.set("nope", "x", Target::Action("quit".into())).is_err());
        assert!(
            km.set("normal", "x", Target::Action("no.such".into()))
                .is_err()
        );
        assert!(
            km.set("normal", "<Bad>", Target::Action("quit".into()))
                .is_err()
        );
    }

    #[test]
    fn hint_keys_follow_remaps() {
        let mut km = Keymap::defaults();
        let chain = ["worlds", "normal", "global"];
        assert_eq!(km.hint_keys(&chain, "worlds.backup", 2), "b");
        km.set("worlds", "B", Target::Action("worlds.backup".into()))
            .unwrap();
        assert_eq!(km.hint_keys(&chain, "worlds.backup", 2), "B/b");
        km.del("worlds", "b").unwrap();
        km.del("worlds", "B").unwrap();
        assert_eq!(km.hint_keys(&chain, "worlds.backup", 2), "");
        assert_eq!(km.hint_keys(&["global"], "tab.next", 2), "gt/Tab");
    }

    #[test]
    fn every_default_parses_and_has_canon() {
        for d in ACTIONS {
            for k in d.keys {
                assert!(parse_seq(k, Key::plain('\\')).is_ok(), "{k}");
            }
            assert!(!canon_keys(d.name).is_empty(), "{}", d.name);
            assert!(is_context(d.ctx), "{}", d.ctx);
        }
    }
}
