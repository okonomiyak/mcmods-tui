//! 表示言語 (Phase 2 で本実装)。
use crate::keymap::ActionDef;

pub fn action_desc(d: &ActionDef) -> &'static str {
    d.ja
}
