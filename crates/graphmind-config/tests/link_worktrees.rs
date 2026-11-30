use graphmind_config::Registry;
use std::process::Command;

/// Toggling the setting changes no flag here (linking is already on), but it still saves the
/// `repo_id` it backfilled on the project.
#[test]
fn toggling_persists_a_backfilled_repo_id_even_when_no_flag_changes() {
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("HOME", home.path()) };
    let repo = home.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&repo).status().unwrap().success());
    Registry::register(repo.to_str().unwrap(), Some("main-wt"), &[]);
    Registry::update_project("main-wt", |p| p.repo_id = None);

    assert!(Registry::set_link_worktrees("main-wt", true));
    assert!(Registry::get("main-wt").unwrap().repo_id.is_some());
    assert!(Registry::worktrees_linked("main-wt"));
}
