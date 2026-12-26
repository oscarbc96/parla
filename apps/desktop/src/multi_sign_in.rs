//! One sign-in screen over several providers' sign-ins: every provider's
//! options are listed (ids are prefixed with the provider's position), and a
//! run or a sign-out goes to the provider it belongs to. Provider-neutral: it
//! never names a provider.

use std::rc::Rc;

use components::sign_in::{
    HostTask, HostWindow, SignIn, SignInError, SignInHost, SignInInsets, SignInOption,
    SignInResult, SignInText,
};
use components::workspace_picker::RefreshStep;
use futures::channel::mpsc::UnboundedSender;
use settings::WorkspaceKey;

type Part = (Option<String>, Rc<dyn SignIn>);

pub struct MultiSignIn {
    parts: Vec<Part>,
}

impl MultiSignIn {
    pub fn new(parts: Vec<Part>) -> Self {
        Self { parts }
    }
}

fn join(index: usize, id: &str) -> String {
    format!("{index}:{id}")
}

fn split(id: &str) -> Option<(usize, &str)> {
    let (i, rest) = id.split_once(':')?;
    Some((i.parse().ok()?, rest))
}

impl SignIn for MultiSignIn {
    fn provider_name(&self) -> String {
        self.parts
            .iter()
            .map(|(_, s)| s.provider_name())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn notice(&self) -> Vec<SignInText> {
        self.parts.iter().flat_map(|(_, s)| s.notice()).collect()
    }

    fn options(&self) -> Vec<SignInOption> {
        self.parts
            .iter()
            .enumerate()
            .flat_map(|(i, (_, s))| {
                s.options().into_iter().map(move |mut o| {
                    o.id = join(i, &o.id);
                    o
                })
            })
            .collect()
    }

    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        progress: UnboundedSender<RefreshStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        let Some((i, inner)) = split(option) else {
            return components::sign_in::host_ready(Err(SignInError::Failed(
                i18n::LocalizedText::new("parla", "shell-unknown-sign-in-option").into(),
            )));
        };
        let Some((_, s)) = self.parts.get(i) else {
            return components::sign_in::host_ready(Err(SignInError::Failed(
                i18n::LocalizedText::new("parla", "shell-unknown-sign-in-option").into(),
            )));
        };
        let task = s.run(inner, values, progress, host);
        Box::pin(async move {
            task.await.map_err(|e| match e {
                SignInError::SwitchTo { option, reason } => SignInError::SwitchTo {
                    option: join(i, &option),
                    reason,
                },
                other => other,
            })
        })
    }

    fn set_top_inset(&self, inset: f32) {
        for (_, s) in &self.parts {
            s.set_top_inset(inset);
        }
    }

    fn set_window_insets(&self, insets: SignInInsets) {
        for (_, s) in &self.parts {
            s.set_window_insets(insets);
        }
    }

    fn layout_window(&self, window: &dyn HostWindow) {
        for (_, s) in &self.parts {
            s.layout_window(window);
        }
    }

    fn sign_out(&self, ws: &WorkspaceKey) -> HostTask<Result<(), String>> {
        let owner = self
            .parts
            .iter()
            .find(|(id, _)| id.as_deref() == Some(ws.provider.0.as_str()))
            .or(self.parts.first());
        match owner {
            Some((_, s)) => s.sign_out(ws),
            None => components::sign_in::host_ready(Ok(())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Part1 {
        name: &'static str,
        outs: Rc<RefCell<Vec<WorkspaceKey>>>,
        runs: Rc<RefCell<Vec<String>>>,
        insets: Rc<RefCell<Vec<SignInInsets>>>,
    }

    impl SignIn for Part1 {
        fn provider_name(&self) -> String {
            self.name.into()
        }
        fn notice(&self) -> Vec<SignInText> {
            vec![SignInText::Plain(format!("notice {}", self.name))]
        }
        fn options(&self) -> Vec<SignInOption> {
            vec![SignInOption {
                id: "go".into(),
                label: "Go".into(),
                fields: vec![],
                help: None,
                copy: None,
            }]
        }
        fn run(
            &self,
            option: &str,
            _: Vec<(String, String)>,
            _: UnboundedSender<RefreshStep>,
            _: &dyn SignInHost,
        ) -> HostTask<Result<SignInResult, SignInError>> {
            self.runs
                .borrow_mut()
                .push(format!("{}:{option}", self.name));
            components::sign_in::host_ready(Err(SignInError::SwitchTo {
                option: "other".into(),
                reason: "why".into(),
            }))
        }
        fn set_window_insets(&self, insets: SignInInsets) {
            self.insets.borrow_mut().push(insets);
        }
        fn sign_out(&self, ws: &WorkspaceKey) -> HostTask<Result<(), String>> {
            self.outs.borrow_mut().push(ws.clone());
            components::sign_in::host_ready(Ok(()))
        }
    }

    type Outs = Rc<RefCell<Vec<WorkspaceKey>>>;

    fn two() -> (MultiSignIn, Rc<RefCell<Vec<String>>>, [Outs; 2]) {
        let runs = Rc::new(RefCell::new(Vec::new()));
        let outs = [
            Rc::new(RefCell::new(Vec::new())),
            Rc::new(RefCell::new(Vec::new())),
        ];
        let mk = |name, o: &Outs| -> Rc<dyn SignIn> {
            Rc::new(Part1 {
                name,
                outs: o.clone(),
                runs: runs.clone(),
                insets: Default::default(),
            })
        };
        let m = MultiSignIn::new(vec![
            (Some("a".into()), mk("A", &outs[0])),
            (Some("b".into()), mk("B", &outs[1])),
        ]);
        (m, runs, outs)
    }

    #[test]
    fn window_insets_reach_every_provider() {
        let seen: [Rc<RefCell<Vec<SignInInsets>>>; 2] = Default::default();
        let part = |insets: &Rc<RefCell<Vec<SignInInsets>>>| -> Rc<dyn SignIn> {
            Rc::new(Part1 {
                name: "A",
                outs: Default::default(),
                runs: Default::default(),
                insets: insets.clone(),
            })
        };
        let m = MultiSignIn::new(vec![
            (Some("a".into()), part(&seen[0])),
            (Some("b".into()), part(&seen[1])),
        ]);
        let insets = SignInInsets {
            top: 44.0,
            left: 330.0,
            bottom: 32.0,
        };
        m.set_window_insets(insets);
        assert!(seen.iter().all(|s| *s.borrow() == [insets]));
    }

    #[test]
    fn lists_every_providers_options_and_notices() {
        let (m, _, _) = two();
        let ids: Vec<_> = m.options().into_iter().map(|o| o.id).collect();
        assert_eq!(ids, ["0:go", "1:go"]);
        assert_eq!(m.notice().len(), 2);
        assert_eq!(m.provider_name(), "A, B");
    }

    #[gpui::test]
    fn runs_and_signs_out_in_the_owning_provider(cx: &mut gpui::TestAppContext) {
        let (m, runs, outs) = two();
        let (tx, _rx) = futures::channel::mpsc::unbounded();
        let executor = cx.foreground_executor().clone();
        let window = cx.add_empty_window();
        window.update(|_, cx| {
            i18n::gpui::init(
                cx,
                &[crate::catalog()],
                i18n::LocalePref::Code("en".parse().unwrap()),
            )
        });
        let result = window.update(|window, cx| {
            let host = components::sign_in::GpuiHost::new(window, cx);
            m.run("1:go", vec![], tx, &host)
        });
        let Err(err) = executor.block_test(result) else {
            panic!("the part answers with an error");
        };
        assert_eq!(*runs.borrow(), ["B:go"]);
        // The option a provider asks to switch to keeps its prefix.
        assert!(matches!(err, SignInError::SwitchTo { option, .. } if option == "1:other"));

        let ws = WorkspaceKey::new("a", "w");
        executor.block_test(m.sign_out(&ws)).unwrap();
        assert_eq!(outs[0].borrow().len(), 1);
        assert!(outs[1].borrow().is_empty());
    }
}
