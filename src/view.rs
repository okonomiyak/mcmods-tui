//! 絞り込みと並べ替え (エントリへの添字の列としてのビュー)。

use crate::api::UpdateStatus;
use crate::mods::ModEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Updates,
    Disabled,
    NotFound,
    MissingDeps,
    ClientOnly,
}

impl Filter {
    pub const ALL: [Filter; 6] = [
        Filter::All,
        Filter::Updates,
        Filter::Disabled,
        Filter::NotFound,
        Filter::MissingDeps,
        Filter::ClientOnly,
    ];

    pub fn label(self) -> String {
        match self {
            Filter::All => crate::t!("view.all"),
            Filter::Updates => crate::t!("view.has_update"),
            Filter::Disabled => crate::t!("app.disabled"),
            Filter::NotFound => crate::t!("view.not_found"),
            Filter::MissingDeps => crate::t!("view.missing_deps"),
            Filter::ClientOnly => crate::t!("ui.client_only"),
        }
    }

    pub fn next(self) -> Filter {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn parse(s: &str) -> Option<Filter> {
        Some(match s {
            "all" => Filter::All,
            "update" | "updates" => Filter::Updates,
            "disabled" => Filter::Disabled,
            "notfound" => Filter::NotFound,
            "deps" => Filter::MissingDeps,
            "client" => Filter::ClientOnly,
            _ => return None,
        })
    }

    pub fn matches(self, e: &ModEntry) -> bool {
        match self {
            Filter::All => true,
            Filter::Updates => e.update.is_available(),
            Filter::Disabled => !e.enabled,
            Filter::NotFound => e.update == UpdateStatus::NotFound,
            Filter::MissingDeps => !e.missing_deps.is_empty(),
            Filter::ClientOnly => e.client_only,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Name,
    Status,
    Update,
    Source,
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [
        SortKey::Name,
        SortKey::Status,
        SortKey::Update,
        SortKey::Source,
    ];

    pub fn label(self) -> String {
        match self {
            SortKey::Name => crate::t!("ui.name"),
            SortKey::Status => crate::t!("view.status"),
            SortKey::Update => crate::t!("ui.update_2"),
            SortKey::Source => crate::t!("ui.source"),
        }
    }

    pub fn next(self) -> SortKey {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn parse(s: &str) -> Option<SortKey> {
        Some(match s {
            "name" => SortKey::Name,
            "status" => SortKey::Status,
            "update" => SortKey::Update,
            "source" => SortKey::Source,
            _ => return None,
        })
    }

    fn rank(self, e: &ModEntry) -> u8 {
        match self {
            SortKey::Name => 0,
            SortKey::Status => u8::from(!e.enabled),
            SortKey::Update => u8::from(!e.update.is_available()),
            SortKey::Source => match e.update.source_label() {
                "MR" => 0,
                "CF" => 1,
                _ => 2,
            },
        }
    }
}

/// フィルタ後に並べ替えたエントリの添字を返す。
pub fn build_view(entries: &[ModEntry], filter: Filter, sort: SortKey) -> Vec<usize> {
    let mut v: Vec<usize> = (0..entries.len())
        .filter(|&i| filter.matches(&entries[i]))
        .collect();
    v.sort_by(|&a, &b| {
        let (ea, eb) = (&entries[a], &entries[b]);
        sort.rank(ea)
            .cmp(&sort.rank(eb))
            .then_with(|| ea.name.to_lowercase().cmp(&eb.name.to_lowercase()))
            .then_with(|| ea.file_name.cmp(&eb.file_name))
    });
    v
}
