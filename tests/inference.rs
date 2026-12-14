use mcmods_tui::api::{infer_loader, infer_mc_version, is_release_like};
use mcmods_tui::mods::Loader;

#[test]
fn release_like() {
    for v in ["1.20.1", "26.1", "1.21", "1.7.10", "1.0"] {
        assert!(is_release_like(v), "{v}");
    }
    for v in [
        "23w45a",
        "1.20.1-pre1",
        "1.20.1-rc1",
        "",
        "1",
        "1.2.3.4",
        "a.b",
        "1..2",
        "1.20.",
        ".1.2",
        "1.x",
    ] {
        assert!(!is_release_like(v), "{v:?}");
    }
}

#[test]
fn infer_mc_most_frequent_release() {
    assert_eq!(
        infer_mc_version(["1.20.1", "1.20.1", "1.19.2"]).as_deref(),
        Some("1.20.1")
    );
    assert_eq!(
        infer_mc_version(["23w45a", "23w45a", "23w45a", "1.19.2"]).as_deref(),
        Some("1.19.2"),
        "snapshots ignored"
    );
    assert_eq!(infer_mc_version(["23w45a", "1.20.1-pre1"]), None);
    assert_eq!(infer_mc_version(Vec::<&str>::new()), None);
}

#[test]
fn infer_mc_tie_prefers_higher_version_numerically() {
    assert_eq!(
        infer_mc_version(["1.9.4", "1.20.1"]).as_deref(),
        Some("1.20.1"),
        "numeric not lexical"
    );
    assert_eq!(
        infer_mc_version(["1.20.1", "1.9.4", "1.20.1", "1.9.4"]).as_deref(),
        Some("1.20.1")
    );
    assert_eq!(
        infer_mc_version(["1.21", "1.20.6"]).as_deref(),
        Some("1.21")
    );
    assert_eq!(
        infer_mc_version(["26.1", "1.21.4"]).as_deref(),
        Some("26.1")
    );
    assert_eq!(
        infer_mc_version(["1.20", "1.20.1"]).as_deref(),
        Some("1.20.1")
    );
}

#[test]
fn infer_loader_majority() {
    use Loader::*;
    assert_eq!(infer_loader([Fabric, Forge, Fabric]), Some(Fabric));
    assert_eq!(infer_loader([Forge, Forge, Fabric, Quilt]), Some(Forge));
    assert_eq!(infer_loader(Vec::<Loader>::new()), None);
    assert_eq!(infer_loader([NeoForge]), Some(NeoForge));
}

#[test]
fn loader_compat() {
    use Loader::*;
    let q = Quilt.compatible("1.20.1");
    assert!(q.contains(&Quilt) && q.contains(&Fabric) && q.len() == 2);
    assert_eq!(Fabric.compatible("1.20.1"), vec![Fabric]);
    assert_eq!(Forge.compatible("1.20.1"), vec![Forge]);
    let n = NeoForge.compatible("1.20.1");
    assert!(n.contains(&NeoForge) && n.contains(&Forge) && n.len() == 2);
    assert_eq!(NeoForge.compatible("1.21.1"), vec![NeoForge]);
    assert_eq!(NeoForge.compatible("1.20.4"), vec![NeoForge]);
}

#[test]
fn loader_ids_and_names() {
    use Loader::*;
    assert_eq!(Forge.curseforge_id(), 1);
    assert_eq!(Fabric.curseforge_id(), 4);
    assert_eq!(Quilt.curseforge_id(), 5);
    assert_eq!(NeoForge.curseforge_id(), 6);
    assert_eq!(Fabric.label(), "Fabric");
    assert_eq!(NeoForge.modrinth_name(), "neoforge");
}
