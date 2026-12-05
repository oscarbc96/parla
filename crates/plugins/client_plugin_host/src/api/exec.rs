//! `parla:client-plugin/exec`: one local program with fixed commands (spec 7.4).
//!
//! Checked here, before the backend runs anything: the argument count and
//! sizes and the length of the program name, the grant (the program, where it resolves now against where it
//! resolved at consent, and the argument shapes), and at most 2 runs at a
//! time and 30 a minute per instance. A run whose arguments are only a
//! `write` shape changes something outside Parla: it is refused unless the
//! instance is handling a user action (the rule of `ui.copy`), the user is
//! asked about each one through the backend before it runs (the call's clock
//! is stopped while they read), and at most 6 of them are asked about a
//! minute. Every run is written to the instance log: the
//! program, its arguments, the exit code and the duration, never the output
//! and never the free text of a write. The line is bounded whatever the
//! guest passes: at most [`MAX_ARGS`] arguments (then `+N more`), a size in
//! place of an oversized argument or program name, and
//! [`MAX_LOG_LINE_BYTES`] in all.

use std::sync::Arc;
use std::time::Instant;

use domain::Capabilities;

use super::parla::client_plugin::exec::{ExecOutput, Host};
use super::parla::client_plugin::types;
use crate::backend::{ApiError, ExecRequest, HostBackend, WriteRun};
use crate::caps::{self, CallContext, Denied, ExecMatch, Grant, HostCall, Origin};
use crate::clock::CallClock;
use crate::context::Limiter;
use crate::linker::{Handling, PluginState};
use crate::manifest::{ArgPattern, PluginId};

/// Most arguments of one run.
pub const MAX_ARGS: usize = 32;
/// Longest one argument, but the free text of a write shape (`--flag=**`),
/// which is at most [`MAX_TEXT_ARG_BYTES`](crate::manifest::MAX_TEXT_ARG_BYTES).
pub const MAX_ARG_BYTES: usize = 1024;
/// Longest program name: a bare file name, never a path.
pub const MAX_PROGRAM_BYTES: usize = 255;
/// Longest line one run writes to the instance log, before its outcome.
pub const MAX_LOG_LINE_BYTES: usize = 4096;

/// The fixed part of one `run`, owned so no store borrow spans an await.
pub(crate) struct ExecContext {
    pub plugin: PluginId,
    pub grant: Arc<Grant>,
    pub backend: Arc<dyn HostBackend>,
    pub limiter: Arc<Limiter>,
    /// The lower limit that write runs also count against.
    pub writes: Arc<Limiter>,
    /// What the instance is handling: a write shape needs a user action.
    pub handling: Handling,
    /// The clock of the guest call, stopped while the user is asked.
    pub clock: CallClock,
}

impl Host for PluginState {
    async fn run(
        &mut self,
        program: String,
        args: Vec<String>,
    ) -> Result<ExecOutput, types::Error> {
        let ctx = ExecContext {
            plugin: self.plugin_id().clone(),
            grant: self.grant().clone(),
            backend: self.context().backend.clone(),
            limiter: self.exec().clone(),
            writes: self.exec_writes().clone(),
            handling: self.handling(),
            clock: self.clock().clone(),
        };
        let started = Instant::now();
        let line = log_line(&ctx.grant, &program, &args);
        let result = run(ctx, program, args).await;
        let ms = started.elapsed().as_millis();
        match &result {
            Ok(out) => self.log_line(
                "info",
                &format!("{line}: exit {} in {ms} ms", out.exit_code),
            ),
            Err(e) => self.log_line("warn", &format!("{line}: {e} in {ms} ms")),
        }
        let out = result?;
        Ok(ExecOutput {
            exit_code: out.exit_code,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }
}

/// The write shape of the grant that `args` is, if any.
fn write_shape<'a>(
    grant: &'a Grant,
    program: &str,
    args: &[String],
) -> Option<&'a crate::manifest::ArgShape> {
    let rule = grant.exec.iter().find(|e| e.program == program)?;
    match rule.matching(args)? {
        ExecMatch::Write(shape) => Some(shape),
        ExecMatch::Read => None,
    }
}

/// The write as the user is asked about it: the arguments with the free
/// text taken out, and the text by itself. A shape with more than one free
/// text (`--title=** --body=**`) keeps the earlier ones in the arguments,
/// where the prompt shows them whole, and takes out only the last: every
/// text the program gets is shown.
fn write_run(shape: &crate::manifest::ArgShape, program: &str, args: &[String]) -> WriteRun {
    let last = shape
        .0
        .iter()
        .rposition(|pattern| matches!(pattern, ArgPattern::Text(_)));
    let mut text = None;
    let shown = shape
        .0
        .iter()
        .zip(args)
        .enumerate()
        .map(|(i, (pattern, arg))| match pattern {
            ArgPattern::Text(prefix) if Some(i) == last => {
                text = Some(arg[prefix.len()..].to_owned());
                format!("{prefix}{}", WriteRun::TEXT_MARK)
            }
            _ => arg.clone(),
        })
        .collect();
    WriteRun {
        program: program.to_owned(),
        args: shown,
        text,
    }
}

/// What the instance log shows for one value: itself, or its size when it
/// is over `max` bytes.
fn shown(value: &str, max: usize) -> String {
    if value.len() > max {
        format!("<{} bytes>", value.len())
    } else {
        value.to_owned()
    }
}

/// `line` cut to [`MAX_LOG_LINE_BYTES`], on a character boundary.
fn bounded(mut line: String) -> String {
    const MARK: &str = "\u{2026}";
    if line.len() > MAX_LOG_LINE_BYTES {
        let mut end = MAX_LOG_LINE_BYTES - MARK.len();
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
        line.push_str(MARK);
    }
    line
}

/// `exec <program> [args]` for the instance log. The free text of a write
/// (what the user typed) is logged as its size, never its content. Bounded
/// for any input: a call over the limits is refused, but still logged.
fn log_line(grant: &Grant, program: &str, args: &[String]) -> String {
    let name = shown(program, MAX_PROGRAM_BYTES);
    // A call over the limits matches no shape and is not looked up.
    let shape = (program.len() <= MAX_PROGRAM_BYTES && args.len() <= MAX_ARGS)
        .then(|| write_shape(grant, program, args))
        .flatten();
    let Some(shape) = shape else {
        // Never the whole of an argument that is over the limit.
        let list: Vec<String> = args
            .iter()
            .take(MAX_ARGS)
            .map(|a| shown(a, MAX_ARG_BYTES))
            .collect();
        let more = match args.len().saturating_sub(MAX_ARGS) {
            0 => String::new(),
            n => format!(" +{n} more"),
        };
        return bounded(format!("exec {name} {list:?}{more}"));
    };
    let list: Vec<String> = shape
        .0
        .iter()
        .zip(args)
        .map(|(pattern, arg)| match pattern {
            ArgPattern::Text(prefix) => {
                format!("{prefix}<{} bytes>", arg.len() - prefix.len())
            }
            _ => shown(arg, MAX_ARG_BYTES),
        })
        .collect();
    bounded(format!("exec {name} {list:?}"))
}

pub(crate) async fn run(
    ctx: ExecContext,
    program: String,
    args: Vec<String>,
) -> Result<crate::backend::ExecOutput, ApiError> {
    if program.len() > MAX_PROGRAM_BYTES {
        return Err(ApiError::Limit("exec program".to_owned()));
    }
    if args.len() > MAX_ARGS {
        return Err(ApiError::Limit("exec arguments".to_owned()));
    }
    // Only the free text of a granted write shape may be longer, and the
    // shape itself bounds it.
    let shape = write_shape(&ctx.grant, &program, &args);
    let write = shape.map(|shape| write_run(shape, &program, &args));
    let too_long = args.iter().enumerate().any(|(i, a)| {
        let text = shape.is_some_and(|s| matches!(s.0.get(i), Some(ArgPattern::Text(_))));
        !text && a.len() > MAX_ARG_BYTES
    });
    if too_long {
        return Err(ApiError::Limit("exec argument size".to_owned()));
    }
    // Where the program is now; the grant holds where it was at consent.
    let resolved = ctx.backend.exec_resolve(&ctx.plugin, &program);
    let provider = Capabilities::default();
    let cx = CallContext {
        provider: &provider,
        conversation: None,
        message: None,
        origin: match ctx.handling {
            Handling::Background => Origin::Other,
            Handling::Refresh => Origin::View,
            Handling::UserAction => Origin::UserAction { composer: false },
        },
        views: &[],
        workspaces: None,
    };
    let call = HostCall::Exec {
        program,
        resolved,
        args,
    };
    caps::check(&ctx.grant, &call, &cx).map_err(|e| denied(e, &call))?;
    let HostCall::Exec {
        program,
        resolved: Some(path),
        args,
    } = call
    else {
        // The check passes only with a resolved path.
        return Err(ApiError::Denied("exec".to_owned()));
    };
    // A refused call does not use up the plugin's runs.
    let _permit = ctx.limiter.permit()?;
    if let Some(write) = write {
        // Counted before the user is asked: at most six prompts a minute.
        ctx.writes.count()?;
        // A person reads the prompt: that time is not the guest's. The
        // prompt has its own timeout; this one only bounds a backend that
        // never answers.
        let paused = ctx.clock.pause();
        let answer = tokio::time::timeout(
            crate::exec::EXEC_CONFIRM_LIMIT,
            ctx.backend.exec_confirm(&ctx.plugin, write),
        )
        .await;
        drop(paused);
        answer.unwrap_or(Err(ApiError::Cancelled))?;
    }
    ctx.limiter.count()?;
    ctx.backend
        .exec_run(
            &ctx.plugin,
            ExecRequest {
                program,
                path,
                args,
            },
        )
        .await
}

/// `denied` with a text that names the capability and, for a program that
/// is no longer where it was at consent, says it moved. Never a path.
fn denied(e: Denied, call: &HostCall) -> ApiError {
    let program = match call {
        HostCall::Exec { program, .. } => program.as_str(),
        _ => "",
    };
    match e {
        Denied::Missing(need) => ApiError::Denied(need.to_string()),
        Denied::ProgramMoved => ApiError::Denied(format!(
            "exec: {program} moved since it was allowed; the user is asked again"
        )),
        other => ApiError::Denied(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::backend::MemoryBackend;
    use crate::caps::ExecGrant;
    use crate::manifest::{ArgPattern, ArgShape};

    const PATH: &str = "/opt/tools/bin/tool";

    fn shape(parts: &[&str]) -> ArgShape {
        ArgShape(
            parts
                .iter()
                .map(|p| ArgPattern::from_text((*p).to_owned()))
                .collect(),
        )
    }

    fn grant() -> Grant {
        Grant {
            exec: vec![ExecGrant {
                program: "tool".to_owned(),
                path: Some(PathBuf::from(PATH)),
                allow: vec![shape(&["show", "*"]), shape(&["many", "*", "*"])],
                write: vec![shape(&["post", "*", "--body=**"])],
            }],
            ..Grant::default()
        }
    }

    fn ctx(backend: &Arc<MemoryBackend>, grant: Grant) -> ExecContext {
        ExecContext {
            plugin: PluginId::parse("test-plugin").unwrap(),
            grant: Arc::new(grant),
            backend: backend.clone(),
            limiter: Arc::new(Limiter::exec()),
            writes: Arc::new(Limiter::exec_writes()),
            handling: Handling::Background,
            clock: CallClock::default(),
        }
    }

    fn go_as(
        backend: &Arc<MemoryBackend>,
        handling: Handling,
        args: &[&str],
    ) -> Result<crate::backend::ExecOutput, ApiError> {
        rt().block_on(run(
            ExecContext {
                handling,
                ..ctx(backend, grant())
            },
            "tool".to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
        ))
    }

    fn backend() -> Arc<MemoryBackend> {
        let backend = Arc::new(MemoryBackend::new());
        backend.set_program("tool", PATH);
        backend
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    fn go(
        backend: &Arc<MemoryBackend>,
        grant: Grant,
        program: &str,
        args: &[&str],
    ) -> Result<crate::backend::ExecOutput, ApiError> {
        rt().block_on(run(
            ctx(backend, grant),
            program.to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
        ))
    }

    #[test]
    fn a_granted_run_reaches_the_backend_with_the_resolved_path() {
        let backend = backend();
        let out = go(&backend, grant(), "tool", &["show", "12"]).unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.stdout, b"show 12\n");
        assert_eq!(
            backend.exec_requests(),
            [ExecRequest {
                program: "tool".to_owned(),
                path: PathBuf::from(PATH),
                args: vec!["show".to_owned(), "12".to_owned()],
            }]
        );
    }

    #[test]
    fn no_rule_for_the_program_is_denied() {
        let backend = backend();
        backend.set_program("other", "/opt/tools/bin/other");
        for grant in [Grant::default(), grant()] {
            let err = go(&backend, grant, "other", &["show", "12"]).unwrap_err();
            assert_eq!(err, ApiError::Denied("exec: other".to_owned()));
        }
        assert!(backend.exec_requests().is_empty());
    }

    #[test]
    fn a_shape_that_is_not_granted_is_denied() {
        let backend = backend();
        for args in [
            &["delete", "12"][..],
            &["show"],
            &["show", "12", "extra"],
            &["show", "--web"],
            &["show", "../12"],
        ] {
            let err = go(&backend, grant(), "tool", args).unwrap_err();
            assert_eq!(err, ApiError::Denied("exec: tool".to_owned()), "{args:?}");
        }
        assert!(backend.exec_requests().is_empty());
    }

    #[test]
    fn a_moved_program_is_denied_without_its_path() {
        let backend = backend();
        backend.set_program("tool", "/tmp/elsewhere/tool");
        let err = go(&backend, grant(), "tool", &["show", "12"]).unwrap_err();
        let ApiError::Denied(why) = &err else {
            panic!("{err:?}");
        };
        assert!(why.contains("moved"), "{why}");
        assert!(!why.contains('/'), "{why}");

        // Gone from the PATH altogether.
        backend.remove_program("tool");
        let err = go(&backend, grant(), "tool", &["show", "12"]).unwrap_err();
        assert!(
            matches!(&err, ApiError::Denied(why) if why.contains("moved")),
            "{err:?}"
        );

        // Never resolved at consent.
        backend.set_program("tool", PATH);
        let mut unresolved = grant();
        unresolved.exec[0].path = None;
        let err = go(&backend, unresolved, "tool", &["show", "12"]).unwrap_err();
        assert!(
            matches!(&err, ApiError::Denied(why) if why.contains("moved")),
            "{err:?}"
        );
        assert!(backend.exec_requests().is_empty());
    }

    #[test]
    fn argument_limits_are_enforced_first() {
        let backend = backend();
        let many: Vec<&str> = std::iter::repeat_n("x", MAX_ARGS + 1).collect();
        let err = go(&backend, grant(), "tool", &many).unwrap_err();
        assert_eq!(err, ApiError::Limit("exec arguments".to_owned()));

        let long = "x".repeat(MAX_ARG_BYTES + 1);
        let err = go(&backend, grant(), "tool", &["show", &long]).unwrap_err();
        assert_eq!(err, ApiError::Limit("exec argument size".to_owned()));

        let fits = "x".repeat(MAX_ARG_BYTES);
        go(&backend, grant(), "tool", &["show", &fits]).unwrap();
        assert_eq!(backend.exec_requests().len(), 1);
    }

    #[test]
    fn thirty_runs_a_minute_and_refusals_do_not_count() {
        let backend = backend();
        let c = ctx(&backend, grant());
        let again = |c: &ExecContext| ExecContext {
            plugin: c.plugin.clone(),
            grant: c.grant.clone(),
            backend: c.backend.clone(),
            limiter: c.limiter.clone(),
            writes: c.writes.clone(),
            handling: c.handling,
            clock: c.clock.clone(),
        };
        let args = |a: &[&str]| a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        rt().block_on(async {
            for _ in 0..crate::context::EXEC_PER_MINUTE {
                // A refused call in between uses up nothing.
                run(again(&c), "tool".to_owned(), args(&["delete", "1"]))
                    .await
                    .unwrap_err();
                run(again(&c), "tool".to_owned(), args(&["show", "1"]))
                    .await
                    .unwrap();
            }
            let err = run(again(&c), "tool".to_owned(), args(&["show", "1"]))
                .await
                .unwrap_err();
            assert_eq!(err, ApiError::Limit("exec rate".to_owned()));
        });
        assert_eq!(
            backend.exec_requests().len(),
            crate::context::EXEC_PER_MINUTE as usize
        );
    }

    #[test]
    fn two_runs_at_a_time() {
        let backend = backend();
        let c = ctx(&backend, grant());
        let _a = c.limiter.permit().unwrap();
        let _b = c.limiter.permit().unwrap();
        let err = rt()
            .block_on(run(
                c,
                "tool".to_owned(),
                vec!["show".to_owned(), "1".to_owned()],
            ))
            .unwrap_err();
        assert_eq!(err, ApiError::Limit("exec rate".to_owned()));
        assert!(backend.exec_requests().is_empty());
    }

    #[test]
    fn a_backend_error_is_passed_on() {
        let backend = backend();
        backend.script_exec(Err(ApiError::Limit("exec time".to_owned())));
        let err = go(&backend, grant(), "tool", &["show", "1"]).unwrap_err();
        assert_eq!(err, ApiError::Limit("exec time".to_owned()));
    }

    #[test]
    fn a_write_shape_runs_only_while_handling_a_user_action() {
        let backend = backend();
        let args = ["post", "12", "--body=Looks good"];
        for handling in [Handling::Background, Handling::Refresh] {
            let err = go_as(&backend, handling, &args).unwrap_err();
            assert_eq!(
                err,
                ApiError::Denied("only while handling a user action".to_owned()),
                "{handling:?}"
            );
        }
        assert!(backend.exec_requests().is_empty());

        go_as(&backend, Handling::UserAction, &args).unwrap();
        assert_eq!(
            backend.exec_requests()[0].args,
            ["post", "12", "--body=Looks good"]
        );
        // A read shape runs whatever the instance handles.
        go_as(&backend, Handling::Background, &["show", "12"]).unwrap();
    }

    #[test]
    fn the_user_is_asked_about_a_write_before_it_runs() {
        let backend = backend();
        go_as(
            &backend,
            Handling::UserAction,
            &["post", "12", "--body=Looks good\nto me"],
        )
        .unwrap();
        // The command without the text, and the text by itself.
        assert_eq!(
            backend.exec_confirms(),
            [WriteRun {
                program: "tool".to_owned(),
                args: vec![
                    "post".to_owned(),
                    "12".to_owned(),
                    "--body=\u{2026}".to_owned()
                ],
                text: Some("Looks good\nto me".to_owned()),
            }]
        );
        assert_eq!(backend.exec_requests().len(), 1);
        // A read is never asked about, nor a write that is refused anyway.
        go_as(&backend, Handling::UserAction, &["show", "12"]).unwrap();
        go_as(&backend, Handling::Refresh, &["post", "12", "--body=x"]).unwrap_err();
        assert_eq!(backend.exec_confirms().len(), 1);
    }

    #[test]
    fn a_declined_write_never_runs() {
        let backend = backend();
        let args = ["post", "12", "--body=Looks good"];
        backend.script_exec_confirm(std::time::Duration::ZERO, Err(ApiError::Cancelled));
        let err = go_as(&backend, Handling::UserAction, &args).unwrap_err();
        assert_eq!(err, ApiError::Cancelled);
        assert!(backend.exec_requests().is_empty());
        assert_eq!(backend.exec_confirms().len(), 1);
        // Asked again the next time, and allowed then.
        go_as(&backend, Handling::UserAction, &args).unwrap();
        assert_eq!(backend.exec_requests().len(), 1);
    }

    #[test]
    fn a_backend_with_nobody_to_ask_refuses_every_write() {
        /// Runs anything, but keeps the trait's default confirmation.
        struct NoPrompt(Arc<MemoryBackend>);
        impl HostBackend for NoPrompt {
            fn app_info(&self) -> crate::backend::AppInfo {
                self.0.app_info()
            }
            fn http_fetch(
                &self,
                plugin: &PluginId,
                request: crate::backend::HttpRequest,
                max_body: usize,
            ) -> futures::future::BoxFuture<'_, Result<crate::backend::HttpResponse, ApiError>>
            {
                self.0.http_fetch(plugin, request, max_body)
            }
            fn secret_get(
                &self,
                plugin: &PluginId,
                key: &str,
            ) -> futures::future::BoxFuture<'_, Result<Option<String>, ApiError>> {
                self.0.secret_get(plugin, key)
            }
            fn secret_set(
                &self,
                plugin: &PluginId,
                key: &str,
                value: &str,
            ) -> futures::future::BoxFuture<'_, Result<(), ApiError>> {
                self.0.secret_set(plugin, key, value)
            }
            fn secret_delete(
                &self,
                plugin: &PluginId,
                key: &str,
            ) -> futures::future::BoxFuture<'_, Result<(), ApiError>> {
                self.0.secret_delete(plugin, key)
            }
            fn secret_keys(
                &self,
                plugin: &PluginId,
            ) -> futures::future::BoxFuture<'_, Result<Vec<String>, ApiError>> {
                self.0.secret_keys(plugin)
            }
            fn setting(
                &self,
                plugin: &PluginId,
                key: &str,
            ) -> futures::future::BoxFuture<
                '_,
                Result<Option<crate::backend::SettingValue>, ApiError>,
            > {
                self.0.setting(plugin, key)
            }
            fn exec_resolve(&self, plugin: &PluginId, program: &str) -> Option<PathBuf> {
                self.0.exec_resolve(plugin, program)
            }
            fn exec_run(
                &self,
                plugin: &PluginId,
                request: ExecRequest,
            ) -> futures::future::BoxFuture<'_, Result<crate::backend::ExecOutput, ApiError>>
            {
                self.0.exec_run(plugin, request)
            }
        }
        let memory = backend();
        let c = ExecContext {
            backend: Arc::new(NoPrompt(memory.clone())),
            handling: Handling::UserAction,
            ..ctx(&memory, grant())
        };
        let args = ["post", "12", "--body=x"].map(str::to_owned).to_vec();
        let err = rt().block_on(run(c, "tool".to_owned(), args)).unwrap_err();
        assert!(matches!(err, ApiError::Denied(_)), "{err:?}");
        assert!(memory.exec_requests().is_empty());
    }

    #[test]
    fn a_write_text_takes_what_a_star_refuses_up_to_its_limit() {
        let backend = backend();
        let text = "--body=-why? #12 https://code.example.test/a/../b 100%\nmore";
        go_as(&backend, Handling::UserAction, &["post", "12", text]).unwrap();
        assert_eq!(backend.exec_requests()[0].args[2], text);

        let most = format!("--body={}", "x".repeat(crate::manifest::MAX_TEXT_ARG_BYTES));
        go_as(&backend, Handling::UserAction, &["post", "12", &most]).unwrap();

        let over = format!("{most}x");
        let err = go_as(&backend, Handling::UserAction, &["post", "12", &over]).unwrap_err();
        assert_eq!(err, ApiError::Limit("exec argument size".to_owned()));

        for refused in ["--body=", "--body=a\0b", "--bodies=x"] {
            let err = go_as(&backend, Handling::UserAction, &["post", "12", refused]).unwrap_err();
            assert_eq!(
                err,
                ApiError::Denied("exec: tool".to_owned()),
                "{refused:?}"
            );
        }
        // The other arguments of a write shape keep the 1 KB limit.
        let long = "1".repeat(MAX_ARG_BYTES + 1);
        let err = go_as(&backend, Handling::UserAction, &["post", &long, "--body=x"]).unwrap_err();
        assert_eq!(err, ApiError::Limit("exec argument size".to_owned()));
        assert_eq!(backend.exec_requests().len(), 2);
    }

    #[test]
    fn six_writes_a_minute_and_reads_go_on() {
        let backend = backend();
        let c = ExecContext {
            handling: Handling::UserAction,
            ..ctx(&backend, grant())
        };
        let again = |c: &ExecContext| ExecContext {
            plugin: c.plugin.clone(),
            grant: c.grant.clone(),
            backend: c.backend.clone(),
            limiter: c.limiter.clone(),
            writes: c.writes.clone(),
            handling: c.handling,
            clock: c.clock.clone(),
        };
        let args = |a: &[&str]| a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        rt().block_on(async {
            for _ in 0..crate::context::EXEC_WRITES_PER_MINUTE {
                run(
                    again(&c),
                    "tool".to_owned(),
                    args(&["post", "1", "--body=x"]),
                )
                .await
                .unwrap();
            }
            let err = run(
                again(&c),
                "tool".to_owned(),
                args(&["post", "1", "--body=x"]),
            )
            .await
            .unwrap_err();
            assert_eq!(err, ApiError::Limit("exec rate".to_owned()));
            run(again(&c), "tool".to_owned(), args(&["show", "1"]))
                .await
                .unwrap();
        });
        assert_eq!(
            backend.exec_requests().len(),
            crate::context::EXEC_WRITES_PER_MINUTE as usize + 1
        );
    }

    #[test]
    fn a_write_with_two_texts_shows_both_to_the_user() {
        let issue = shape(&["issue", "create", "-R", "*", "--title=**", "--body=**"]);
        let args: Vec<String> = [
            "issue",
            "create",
            "-R",
            "o/r",
            "--title=Crash? #12",
            "--body=Steps\n1. open",
        ]
        .map(str::to_owned)
        .to_vec();
        let run = write_run(&issue, "gh", &args);
        assert_eq!(
            run.args,
            [
                "issue",
                "create",
                "-R",
                "o/r",
                "--title=Crash? #12",
                "--body=\u{2026}"
            ]
        );
        assert_eq!(run.text.as_deref(), Some("Steps\n1. open"));
        // One text: taken out, as before.
        let one = write_run(
            &shape(&["post", "*", "--body=**"]),
            "tool",
            &["post", "1", "--body=hi"].map(str::to_owned),
        );
        assert_eq!(one.args, ["post", "1", "--body=\u{2026}"]);
        assert_eq!(one.text.as_deref(), Some("hi"));
    }

    #[test]
    fn the_log_line_never_holds_the_text_of_a_write() {
        let args = |a: &[&str]| a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        let line = log_line(&grant(), "tool", &args(&["post", "12", "--body=a secret"]));
        assert_eq!(line, r#"exec tool ["post", "12", "--body=<8 bytes>"]"#);
        let line = log_line(&grant(), "tool", &args(&["show", "12"]));
        assert_eq!(line, r#"exec tool ["show", "12"]"#);
        let long = "x".repeat(MAX_ARG_BYTES + 1);
        let line = log_line(&grant(), "tool", &args(&["show", &long]));
        assert_eq!(line, r#"exec tool ["show", "<1025 bytes>"]"#);
    }

    #[test]
    fn a_huge_call_is_refused_and_its_log_line_is_bounded() {
        let backend = backend();
        let many: Vec<String> = std::iter::repeat_n("x".to_owned(), 100_000).collect();
        let line = log_line(&grant(), "tool", &many);
        assert!(line.len() <= MAX_LOG_LINE_BYTES, "{}", line.len());
        assert!(line.contains("+99968 more"), "{line}");
        let err = rt()
            .block_on(run(ctx(&backend, grant()), "tool".to_owned(), many))
            .unwrap_err();
        assert_eq!(err, ApiError::Limit("exec arguments".to_owned()));

        let program = "p".repeat(1 << 20);
        let args = vec!["show".to_owned(), "12".to_owned()];
        let line = log_line(&grant(), &program, &args);
        assert!(line.len() <= MAX_LOG_LINE_BYTES, "{}", line.len());
        assert!(line.contains("<1048576 bytes>"), "{line}");
        let err = rt()
            .block_on(run(ctx(&backend, grant()), program, args))
            .unwrap_err();
        assert_eq!(err, ApiError::Limit("exec program".to_owned()));
        assert!(backend.exec_requests().is_empty());

        // Arguments that each fit but together do not: the line is still cut.
        let fits = "\n".repeat(MAX_ARG_BYTES);
        let full: Vec<String> = std::iter::repeat_n(fits, MAX_ARGS).collect();
        let line = log_line(&grant(), "tool", &full);
        assert!(line.len() <= MAX_LOG_LINE_BYTES, "{}", line.len());

        // A write shape's other arguments are capped like any argument.
        let long = "1".repeat(MAX_ARG_BYTES + 1);
        let line = log_line(
            &grant(),
            "tool",
            &["post".to_owned(), long, "--body=x".to_owned()],
        );
        assert_eq!(
            line,
            r#"exec tool ["post", "<1025 bytes>", "--body=<1 bytes>"]"#
        );
    }
}
