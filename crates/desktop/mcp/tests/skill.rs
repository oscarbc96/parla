//! The agent skill: generated from the same registry as the CLI and the MCP
//! server, installed only where the user asked, and rewritten or removed only
//! when Parla wrote it.

use mcp::skill::{Agent, SkillInstaller, skill_md};

fn home(agents: &[&str]) -> (tempfile::TempDir, SkillInstaller) {
    let dir = tempfile::tempdir().unwrap();
    for agent in agents {
        std::fs::create_dir_all(dir.path().join(agent)).unwrap();
    }
    let installer = SkillInstaller::new(dir.path(), dir.path().join("data").join("skills.json"));
    (dir, installer)
}

#[test]
fn skill_cli_help_and_instructions_are_one_text() {
    let skill = skill_md();
    let instructions = mcp::server::INSTRUCTIONS;
    assert!(skill.contains(instructions), "{skill}");
    let mut app = mcp::cli::app();
    assert_eq!(app.get_about().unwrap().to_string(), instructions);
    app.build();
    for tool in mcp::server::tools() {
        let name = tool.name.as_ref();
        let description = tool.description.as_deref().unwrap();
        let heading = format!("### {}\n", name.replace('_', "-"));
        assert!(skill.contains(&heading), "{name}: {skill}");
        assert!(skill.contains(description), "{name}: {skill}");
        let help = app.find_subcommand_mut(name).unwrap().render_long_help();
        let help = help.to_string();
        assert!(help.contains("Examples:"), "{name}: {help}");
        assert!(skill.contains(help.trim_end()), "{name}: {help}");
    }
}

#[test]
fn every_example_is_a_command_the_cli_accepts() {
    let skill = skill_md();
    let examples: Vec<&str> = skill
        .lines()
        .filter_map(|line| line.strip_prefix("  parla "))
        .collect();
    assert!(examples.len() >= mcp::server::tools().len(), "{examples:?}");
    for example in examples {
        // Examples quote only whole arguments.
        let mut args = Vec::new();
        for (i, part) in example.split('"').enumerate() {
            if i % 2 == 1 {
                args.push(part.to_string());
            } else {
                args.extend(part.split_whitespace().map(str::to_string));
            }
        }
        assert!(
            mcp::cli::parse(&args).is_ok_and(|parsed| parsed.is_some()),
            "{example}"
        );
    }
}

#[test]
fn the_skill_has_a_name_a_description_and_a_version() {
    let skill = skill_md();
    let front = skill.strip_prefix("---\n").unwrap();
    let (front, _) = front.split_once("\n---\n").unwrap();
    assert!(front.contains("name: parla\n"), "{front}");
    assert!(front.contains("description: \"Use when "), "{front}");
    let version = format!("version: \"{}\"", env!("CARGO_PKG_VERSION"));
    assert!(front.contains(&version), "{front}");
}

#[test]
fn installs_only_for_the_chosen_agents_and_remembers_the_paths() {
    let (dir, installer) = home(&[".claude", ".codex"]);
    assert_eq!(installer.found(), [Agent::ClaudeCode, Agent::Codex]);
    installer
        .install(&[Agent::ClaudeCode, Agent::Codex])
        .unwrap();

    let claude = dir.path().join(".claude/skills/parla/SKILL.md");
    let codex = dir.path().join(".agents/skills/parla/SKILL.md");
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), skill_md());
    assert_eq!(std::fs::read_to_string(&codex).unwrap(), skill_md());
    assert!(!dir.path().join(".config/opencode").exists());
    assert!(installer.is_installed(Agent::ClaudeCode));
    assert!(!installer.is_installed(Agent::Opencode));
    let state = std::fs::read_to_string(dir.path().join("data/skills.json")).unwrap();
    assert!(state.contains("SKILL.md"), "{state}");

    installer.uninstall().unwrap();
    assert!(!claude.exists() && !codex.exists());
    assert!(!claude.parent().unwrap().exists());
    assert!(!installer.is_installed(Agent::ClaudeCode));
}

#[test]
fn never_replaces_or_removes_a_skill_it_did_not_write() {
    let (dir, installer) = home(&[".config/opencode"]);
    let path = dir.path().join(".config/opencode/skills/parla/SKILL.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "my own skill").unwrap();
    assert_eq!(
        installer.install(&[Agent::Opencode]).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    installer.refresh().unwrap();
    installer.uninstall().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "my own skill");

    // Replaced after the install: still not ours.
    std::fs::remove_file(&path).unwrap();
    installer.install(&[Agent::Opencode]).unwrap();
    std::fs::write(&path, "my own skill").unwrap();
    installer.refresh().unwrap();
    installer.uninstall().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "my own skill");
}

#[test]
fn refresh_rewrites_only_older_copies_that_still_exist() {
    let (dir, installer) = home(&[".claude", ".codex"]);
    installer
        .install(&[Agent::ClaudeCode, Agent::Codex])
        .unwrap();
    let claude = dir.path().join(".claude/skills/parla/SKILL.md");
    let codex = dir.path().join(".agents/skills/parla/SKILL.md");
    let stamp = format!("version: \"{}\"", env!("CARGO_PKG_VERSION"));

    let old = skill_md().replace(&stamp, "version: \"0.0.0\"") + "old\n";
    std::fs::write(&claude, &old).unwrap();
    std::fs::remove_file(&codex).unwrap();
    installer.refresh().unwrap();
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), skill_md());
    assert!(!codex.exists(), "a removed copy stays removed");

    let newer = skill_md().replace(&stamp, "version: \"999.0.0\"");
    std::fs::write(&claude, &newer).unwrap();
    installer.refresh().unwrap();
    assert_eq!(std::fs::read_to_string(&claude).unwrap(), newer);
}
