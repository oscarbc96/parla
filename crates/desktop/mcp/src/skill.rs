//! The agent skill for the command line: a `SKILL.md` generated from the tool
//! registry, installed into the skill folders of the agents on this machine.
//! Parla rewrites and removes only the files it wrote: their paths are kept in
//! a state file and each copy carries the generator mark and a version.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::registry;

const NAME: &str = "parla";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const GENERATOR: &str = "generator: parla";

/// The text of the skill.
pub fn skill_md() -> String {
    let description = serde_json::Value::from(registry::WHEN_TO_USE).to_string();
    let mut out = format!(
        "---\nname: {NAME}\ndescription: {description}\nmetadata:\n  {GENERATOR}\n  version: \"{VERSION}\"\n---\n\n# Parla command line\n\n{}\n\n{}\n\n## Workflow\n\n{}\n\n## Commands\n\n| Command | What it does | Arguments and flags | Example |\n| --- | --- | --- | --- |\n",
        registry::INSTRUCTIONS,
        registry::CLI_GUIDE,
        registry::CLI_WORKFLOW,
    );
    let mut app = crate::cli::app();
    app.build();
    let mut aliases = Vec::new();
    let mut retry = None;
    for spec in registry::TOOLS {
        let name = crate::cli::command_name(spec.name);
        let command = app
            .find_subcommand(&name)
            .expect("every tool is a subcommand");
        out.push_str(&format!(
            "| `{name}` | {} | {} | `{}` |\n",
            spec.description,
            arguments(command),
            spec.examples.first().expect("every tool has an example"),
        ));
        for alias in spec.aliases {
            aliases.push(format!("`parla {alias}` is short for `parla {name}`"));
        }
        retry = retry.or_else(|| {
            let key = command
                .get_arguments()
                .find(|arg| arg.get_long() == Some("idempotency-key"))?;
            Some(key.get_help()?.to_string())
        });
    }
    out.push_str(&format!(
        "\n{}. The underscore forms of the names also work.\n",
        aliases.join("; ")
    ));
    if let Some(retry) = retry {
        out.push_str(&format!(
            "\n## Retrying a send\n\n`--idempotency-key`: {retry}\n"
        ));
    }
    out
}

/// A command's own arguments as the table shows them: positions first, then
/// flags. `--json` and `--workspace` are explained once, above the table.
fn arguments(command: &clap::Command) -> String {
    let mut positions: Vec<_> = command.get_positionals().collect();
    positions.sort_by_key(|arg| arg.get_index());
    let positions = positions.into_iter().map(|arg| {
        let name = arg
            .get_value_names()
            .and_then(|names| names.first())
            .map_or_else(String::new, ToString::to_string);
        if arg.is_required_set() {
            format!("`<{name}>`")
        } else {
            format!("`[{name}]`")
        }
    });
    let mut flags: Vec<_> = command
        .get_arguments()
        .filter(|arg| !arg.is_positional() && !arg.is_hide_set())
        .filter_map(|arg| arg.get_long())
        .filter(|long| !matches!(*long, "json" | "workspace" | "help"))
        .collect();
    // The schema's field order depends on the build's `serde_json` features.
    flags.sort_unstable();
    let flags = flags.into_iter().map(|long| format!("`--{long}`"));
    positions.chain(flags).collect::<Vec<_>>().join(" ")
}

/// An agent that loads skills from a documented folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Opencode,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 3] = [Agent::ClaudeCode, Agent::Opencode, Agent::Codex];

    /// The product's own name.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Opencode => "opencode",
            Self::Codex => "Codex",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Folders {
    /// Present when the agent is installed.
    config: PathBuf,
    skills: PathBuf,
}

/// Installs, refreshes and removes the skill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillInstaller {
    claude: Folders,
    opencode: Folders,
    codex: Folders,
    state: PathBuf,
}

/// `name` in the environment as a directory, when set and not empty.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

impl SkillInstaller {
    /// The agents' folders for this user, honouring their override variables.
    pub fn discover() -> io::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory not found"))?;
        let mut installer = Self::new(&home, settings::paths::data_dir().join("agent_skills.json"));
        if let Some(dir) = env_dir("CLAUDE_CONFIG_DIR") {
            installer.claude = Folders {
                skills: dir.join("skills"),
                config: dir,
            };
        }
        if let Some(dir) = env_dir("XDG_CONFIG_HOME") {
            let config = dir.join("opencode");
            installer.opencode = Folders {
                skills: config.join("skills"),
                config,
            };
        }
        if let Some(dir) = env_dir("CODEX_HOME") {
            installer.codex.config = dir;
        }
        Ok(installer)
    }

    /// The default folders under `home`, remembering installs in `state`.
    pub fn new(home: impl AsRef<Path>, state: impl Into<PathBuf>) -> Self {
        let home = home.as_ref();
        let folders = |config: &str, skills: &str| Folders {
            config: home.join(config),
            skills: home.join(skills),
        };
        Self {
            claude: folders(".claude", ".claude/skills"),
            opencode: folders(".config/opencode", ".config/opencode/skills"),
            // Codex reads user skills from the shared `.agents` folder.
            codex: folders(".codex", ".agents/skills"),
            state: state.into(),
        }
    }

    fn folders(&self, agent: Agent) -> &Folders {
        match agent {
            Agent::ClaudeCode => &self.claude,
            Agent::Opencode => &self.opencode,
            Agent::Codex => &self.codex,
        }
    }

    /// The agents whose configuration folder exists.
    pub fn found(&self) -> Vec<Agent> {
        Agent::ALL
            .into_iter()
            .filter(|agent| self.folders(*agent).config.is_dir())
            .collect()
    }

    fn path(&self, agent: Agent) -> PathBuf {
        self.folders(agent).skills.join(NAME).join("SKILL.md")
    }

    /// Whether Parla wrote this agent's copy and it is still Parla's.
    pub fn is_installed(&self, agent: Agent) -> bool {
        let path = self.path(agent);
        self.written().contains(&path) && ours(&path).is_some()
    }

    /// Whether any copy Parla wrote is still there.
    pub fn any_installed(&self) -> bool {
        self.written().iter().any(|path| ours(path).is_some())
    }

    fn written(&self) -> BTreeSet<PathBuf> {
        std::fs::read(&self.state)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn remember(&self, paths: &BTreeSet<PathBuf>) -> io::Result<()> {
        if let Some(parent) = self.state.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.state, serde_json::to_vec_pretty(paths)?)
    }

    /// Writes the skill for each of `agents`. A `SKILL.md` Parla did not write
    /// is left alone and reported.
    pub fn install(&self, agents: &[Agent]) -> io::Result<()> {
        let mut written = self.written();
        let text = skill_md();
        for &agent in agents {
            let path = self.path(agent);
            if path.symlink_metadata().is_ok() && ours(&path).is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", path.display()),
                ));
            }
            // Remembered first, so a partial install can still be removed.
            written.insert(path.clone());
            self.remember(&written)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, &text)?;
        }
        Ok(())
    }

    /// Removes every copy Parla wrote, and the folder it leaves empty.
    pub fn uninstall(&self) -> io::Result<()> {
        for path in self.written() {
            if ours(&path).is_some() {
                std::fs::remove_file(&path)?;
                if let Some(parent) = path.parent() {
                    // Fails on a folder that holds anything else.
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
        match std::fs::remove_file(&self.state) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Rewrites the copies an older Parla wrote. Removed copies stay removed.
    pub fn refresh(&self) -> io::Result<()> {
        let current = version(VERSION);
        for path in self.written() {
            if ours(&path).is_some_and(|installed| installed < current) {
                std::fs::write(&path, skill_md())?;
            }
        }
        Ok(())
    }
}

fn version(text: &str) -> Vec<u64> {
    text.split(['.', '-', '+'])
        .map_while(|part| part.parse().ok())
        .collect()
}

/// The version stamped on `path`, when it is a skill Parla generated.
fn ours(path: &Path) -> Option<Vec<u64>> {
    let text = std::fs::read_to_string(path).ok()?;
    let (front, _) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    let mut lines = front.lines().map(str::trim);
    lines.clone().find(|line| *line == GENERATOR)?;
    let stamp = lines.find_map(|line| line.strip_prefix("version: "))?;
    Some(version(stamp.trim_matches('"')))
}
