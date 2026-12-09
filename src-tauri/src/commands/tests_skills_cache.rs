//! #49: the Skills listings are kept between window focuses, and a change
//! made anywhere else still shows on the next request: folders added,
//! removed, relinked or edited in client skill folders and the agents CLI
//! folder while the window was unfocused, store commits from the CLI,
//! manifests edited by hand, and the app's own changes. No test here
//! calls an invalidation except the Refresh one.

use std::path::{Path, PathBuf};

use surjection_core::skills::link;
use surjection_core::store::{Operation, Store};

use super::skills::{self, SkillAdoptAction, SkillAdoptChoice, SkillEntryClass, SkillScope};
use super::tests::Fx;
use super::{apply, projects};

const NOTES: &str = "---\nname: repo-notes\ndescription: Notes about this repository.\n---\n";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill_md(dir: &Path, description: &str) {
    let name = dir.file_name().unwrap().to_string_lossy();
    write(
        &dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {description}\n---\n"),
    );
}

/// A junction (Windows) or a symbolic link at `at` to the folder `target`.
fn make_link(at: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(at)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("run mklink");
        assert!(status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).expect("link");
}

fn remove_link(at: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(at).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(at).unwrap();
}

fn claude_skills(fx: &Fx) -> PathBuf {
    fx.th.home().join(".claude").join("skills")
}

/// Claude Code's entries in `scope`: name, class, link target, description.
fn claude_entries(
    fx: &Fx,
    scope: &SkillScope,
) -> Vec<(String, SkillEntryClass, Option<String>, Option<String>)> {
    skills::tool_dirs(&fx.core, scope)
        .unwrap()
        .into_iter()
        .find(|dir| dir.client == "claude-code")
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| {
            (
                entry.name,
                entry.class,
                entry.link_target,
                entry.description,
            )
        })
        .collect()
}

fn skill_ids(fx: &Fx, scope: &SkillScope) -> Vec<String> {
    skills::list(&fx.core, scope)
        .unwrap()
        .skills
        .into_iter()
        .map(|skill| skill.id)
        .collect()
}

fn install_notes(fx: &Fx) {
    let folder = fx.th.projects().join("downloads").join("repo-notes");
    write(&folder.join("SKILL.md"), NOTES);
    skills::install_local(&fx.core, &folder, None, false).unwrap();
}

#[test]
fn skill_folders_changed_outside_show_on_the_next_request() {
    let fx = Fx::new();
    let user = SkillScope::User;
    let claude = claude_skills(&fx);
    std::fs::create_dir_all(&claude).unwrap();
    assert!(claude_entries(&fx, &user).is_empty());
    assert!(
        claude_entries(&fx, &user).is_empty(),
        "kept while nothing changed"
    );

    // Added while the window was unfocused.
    let outside = claude.join("outside");
    skill_md(&outside, "Made by hand.");
    let shown = claude_entries(&fx, &user);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "outside");
    assert_eq!(shown[0].1, SkillEntryClass::Unmanaged);
    assert_eq!(shown[0].3.as_deref(), Some("Made by hand."));

    // Its SKILL.md edited in place.
    skill_md(&outside, "Edited by hand, a little later.");
    assert_eq!(
        claude_entries(&fx, &user)[0].3.as_deref(),
        Some("Edited by hand, a little later.")
    );

    // A link made outside, then pointed somewhere else.
    let first = fx.th.projects().join("first");
    let second = fx.th.projects().join("second");
    skill_md(&first, "The first target.");
    skill_md(&second, "The second target.");
    let linked = claude.join("linked");
    make_link(&linked, &first);
    let shown = claude_entries(&fx, &user);
    let entry = shown.iter().find(|entry| entry.0 == "linked").unwrap();
    assert_eq!(entry.1, SkillEntryClass::Mismatch);
    assert!(entry.2.as_deref().unwrap().ends_with("first"), "{entry:?}");
    assert_eq!(entry.3.as_deref(), Some("The first target."));
    remove_link(&linked);
    make_link(&linked, &second);
    let shown = claude_entries(&fx, &user);
    let entry = shown.iter().find(|entry| entry.0 == "linked").unwrap();
    assert!(entry.2.as_deref().unwrap().ends_with("second"), "{entry:?}");
    assert_eq!(entry.3.as_deref(), Some("The second target."));

    // Removed outside.
    std::fs::remove_dir_all(&outside).unwrap();
    remove_link(&linked);
    assert!(claude_entries(&fx, &user).is_empty());
}

#[test]
fn the_agents_cli_folder_changed_outside_shows_on_the_next_request() {
    let fx = Fx::new();
    let user = SkillScope::User;
    let names = |fx: &Fx| -> Vec<String> {
        skills::list(&fx.core, &user)
            .unwrap()
            .agents_cli
            .unwrap()
            .skills
            .into_iter()
            .map(|skill| skill.name)
            .collect()
    };
    assert!(names(&fx).is_empty());
    let helper = fx.th.home().join(".agents").join("skills").join("helper");
    skill_md(&helper, "From the agents CLI.");
    assert_eq!(names(&fx), ["helper"]);
    std::fs::remove_dir_all(&helper).unwrap();
    assert!(names(&fx).is_empty());
}

/// `surject skills enable` and a commit of another program: the store head
/// and the ledger move, nothing calls the app.
#[test]
fn store_changes_from_the_cli_show_on_the_next_request() {
    let fx = Fx::new();
    let user = SkillScope::User;
    install_notes(&fx);
    std::fs::create_dir_all(claude_skills(&fx)).unwrap();
    let before = skills::list(&fx.core, &user).unwrap();
    assert!(before.skills[0].clients.is_empty());
    assert!(claude_entries(&fx, &user).is_empty());

    let cli = Store::open(
        &fx.core.env,
        fx.core.fs.as_ref(),
        &fx.core.home,
        "surject-cli/0.0.0-test",
    )
    .unwrap()
    .unwrap();
    link::set_enabled(
        &cli,
        &skills::sx(&fx.core),
        "repo-notes",
        &["claude-code".to_owned()],
        true,
        None,
    )
    .unwrap();
    let after = skills::list(&fx.core, &user).unwrap();
    assert_eq!(after.skills[0].clients, ["claude-code"]);
    assert_eq!(after.skills[0].links.len(), 1);
    let shown = claude_entries(&fx, &user);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "repo-notes");
    assert_eq!(shown[0].1, SkillEntryClass::Managed);

    cli.transaction(Operation::new("test.edit", "test: add a skill"), |tx| {
        tx.write(
            "skills/cli-made/SKILL.md",
            "---\nname: cli-made\ndescription: Committed by the CLI.\n---\n".to_owned(),
        )?;
        tx.write(
            "skill-meta/cli-made.toml",
            "schema = 1\nid = \"cli-made\"\nname = \"cli-made\"\n\n[source]\nkind = \"local\"\n"
                .to_owned(),
        )
    })
    .unwrap();
    assert_eq!(skill_ids(&fx, &user), ["cli-made", "repo-notes"]);
}

/// Install, enable, adopt and remove through the app's own commands, each
/// after the listings were kept.
#[test]
fn app_changes_show_at_once() {
    let fx = Fx::new();
    let user = SkillScope::User;
    let claude = claude_skills(&fx);
    std::fs::create_dir_all(&claude).unwrap();
    assert!(skill_ids(&fx, &user).is_empty());
    assert!(claude_entries(&fx, &user).is_empty());

    install_notes(&fx);
    assert_eq!(skill_ids(&fx, &user), ["repo-notes"]);
    skills::set_clients(
        &fx.core,
        "repo-notes",
        &["claude-code".to_owned()],
        true,
        None,
    )
    .unwrap();
    assert_eq!(
        claude_entries(&fx, &user)[0].1,
        SkillEntryClass::Managed,
        "enabled: the link shows"
    );

    // The link deleted outside.
    remove_link(&claude.join("repo-notes"));
    assert!(claude_entries(&fx, &user).is_empty());

    skill_md(&claude.join("notes"), "Made by hand.");
    let shown = claude_entries(&fx, &user);
    let notes = shown.iter().find(|entry| entry.0 == "notes").unwrap();
    assert_eq!(notes.1, SkillEntryClass::Unmanaged);
    let scan = skills::scan_unmanaged(&fx.core, &user, None).unwrap();
    let candidate = scan
        .candidates
        .iter()
        .find(|candidate| candidate.name == "notes")
        .unwrap();
    let choices = [SkillAdoptChoice {
        name: "notes".to_owned(),
        action: SkillAdoptAction::Pick {
            variant: candidate.variants[0].hash.clone(),
        },
    }];
    skills::adopt_folders(&fx.core, &user, None, &choices).unwrap();
    assert_eq!(skill_ids(&fx, &user), ["notes", "repo-notes"]);
    let shown = claude_entries(&fx, &user);
    let notes = shown.iter().find(|entry| entry.0 == "notes").unwrap();
    assert_eq!(notes.1, SkillEntryClass::Managed, "adopted: the link shows");

    skills::remove(&fx.core, "notes").unwrap();
    assert_eq!(skill_ids(&fx, &user), ["repo-notes"]);
    assert!(
        claude_entries(&fx, &user)
            .iter()
            .all(|entry| entry.0 != "notes")
    );
}

#[test]
fn project_folders_changed_outside_show_on_the_next_request() {
    let fx = Fx::new();
    install_notes(&fx);
    let root = fx.th.projects().join("web");
    std::fs::create_dir_all(&root).unwrap();
    let done = projects::init(&fx.core, &root, false, None).unwrap();
    let scope = SkillScope::Project { id: done.id };
    let before = skills::list(&fx.core, &scope).unwrap().project.unwrap();
    assert_eq!(before.trust, projects::ProjectTrust::Trusted);
    assert!(claude_entries(&fx, &scope).is_empty());

    // The manifest edited by hand: its trust is stale.
    let manifest = root.join(".surjection").join("project.local.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, format!("{text}\n# edited by hand\n")).unwrap();
    let after = skills::list(&fx.core, &scope).unwrap().project.unwrap();
    assert_ne!(after.hash, before.hash);
    assert_eq!(after.trust, projects::ProjectTrust::Changed);

    skill_md(
        &root.join(".claude").join("skills").join("local"),
        "Here only.",
    );
    let shown = claude_entries(&fx, &scope);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "local");
}

/// A manifest that is a link to a file elsewhere: an edit of that file
/// shows too. Skipped where this account may not make file links
/// (Windows without Developer Mode).
#[test]
fn a_linked_manifest_edited_outside_shows_on_the_next_request() {
    let fx = Fx::new();
    install_notes(&fx);
    let root = fx.th.projects().join("web");
    std::fs::create_dir_all(&root).unwrap();
    let done = projects::init(&fx.core, &root, false, None).unwrap();
    let scope = SkillScope::Project { id: done.id };
    let manifest = root.join(".surjection").join("project.local.toml");
    let elsewhere = fx.th.projects().join("project.local.toml");
    std::fs::rename(&manifest, &elsewhere).unwrap();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&elsewhere, &manifest).is_ok();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&elsewhere, &manifest).is_ok();
    if !linked {
        return;
    }
    let before = skills::list(&fx.core, &scope).unwrap().project.unwrap();
    let text = std::fs::read_to_string(&elsewhere).unwrap();
    std::fs::write(&elsewhere, format!("{text}\n# edited by hand\n")).unwrap();
    let after = skills::list(&fx.core, &scope).unwrap().project.unwrap();
    assert_ne!(after.hash, before.hash);
}

/// An edit of the store's files that nobody committed changes no key; the
/// Refresh button (and the drift watcher's event) drops the kept listings.
#[test]
fn an_uncommitted_store_edit_shows_after_refresh() {
    let fx = Fx::new();
    let user = SkillScope::User;
    install_notes(&fx);
    let description = |fx: &Fx| {
        skills::list(&fx.core, &user).unwrap().skills[0]
            .description
            .clone()
    };
    assert_eq!(
        description(&fx).as_deref(),
        Some("Notes about this repository.")
    );
    let copy = fx.core.home.store_dir().join("skills").join("repo-notes");
    skill_md(&copy, "Edited in the store, not committed.");
    assert_eq!(
        description(&fx).as_deref(),
        Some("Notes about this repository."),
        "kept: no key changed"
    );
    apply::recheck(&fx.core);
    assert_eq!(
        description(&fx).as_deref(),
        Some("Edited in the store, not committed.")
    );
}
