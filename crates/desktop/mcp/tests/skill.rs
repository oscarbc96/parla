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
        let name = tool.name.replace('_', "-");
        let description = tool.description.as_deref().unwrap();
        let row = format!("| `{name}` | {description} |");
        assert!(skill.contains(&row), "{name}: {skill}");
        let help = app.find_subcommand_mut(&name).unwrap().render_long_help();
        let help = help.to_string();
        assert!(help.contains("Examples:"), "{name}: {help}");
    }
}

#[test]
fn the_skill_explains_workflow_aliases_workspaces_and_retries() {
    let skill = skill_md();
    for text in [
        "## Workflow",
        "allow_writes",
        "check before sending again",
        "`parla read` is short for `parla read-channel`",
        "`parla search` is short for `parla search-messages`",
        "parla send-message C123 \"Hello\" --workspace KEY",
        "`untrusted_`",
        "asked to confirm",
        "audit log",
        "--idempotency-key",
        "parla <command> --help",
    ] {
        assert!(skill.contains(text), "{text}: {skill}");
    }
}

#[test]
fn every_single_workspace_example_names_the_workspace() {
    for tool in mcp::server::tools() {
        let required = tool
            .input_schema
            .get("required")
            .and_then(|names| names.as_array())
            .is_some_and(|names| names.iter().any(|name| name == "workspace"));
        if required {
            let row = row(&skill_md(), &tool.name.replace('_', "-"));
            assert!(row.contains("--workspace KEY"), "{row}");
        }
    }
}

/// The table row of `command`.
fn row(skill: &str, command: &str) -> String {
    let start = format!("| `{command}` |");
    let row = skill.lines().find(|line| line.starts_with(&start));
    row.unwrap_or_else(|| panic!("{command}: {skill}"))
        .to_string()
}

#[test]
fn the_skill_text_snapshot() {
    let version = format!("version: \"{}\"", env!("CARGO_PKG_VERSION"));
    insta::assert_snapshot!(skill_md().replace(&version, "version: \"VERSION\""));
}

#[test]
fn every_example_is_a_command_the_cli_accepts() {
    let skill = skill_md();
    let examples: Vec<&str> = skill
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|code| code.strip_prefix("parla "))
        .filter(|code| !code.contains(['<', '\n']) && code.contains(' '))
        .collect();
    assert!(
        examples.len() >= mcp::server::tools().len() - 4,
        "{examples:?}"
    );
    let mut app = mcp::cli::app();
    app.build();
    let from_help: Vec<String> = app
        .get_subcommands_mut()
        .flat_map(|command| {
            let help = command.render_long_help().to_string();
            help.lines()
                .filter_map(|line| line.strip_prefix("  parla "))
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        from_help.len() >= mcp::server::tools().len(),
        "{from_help:?}"
    );
    for example in examples
        .into_iter()
        .chain(from_help.iter().map(String::as_str))
    {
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

#[test]
fn the_table_lists_positions_in_the_order_they_are_typed() {
    let row = row(&skill_md(), "schedule-message");
    assert!(row.contains("| `<CONVERSATION>` `<AT>` `<TEXT>` "), "{row}");
}
