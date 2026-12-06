//! Outgoing email seam. The default sends nothing; a real SMTP sender
//! implements [`Mailer`] and is installed with `Auth::set_mailer`.

use std::sync::{Mutex, MutexGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub body: String,
}

pub trait Mailer: Send + Sync + 'static {
    /// Whether mail leaves the server. Features that need email (reset by
    /// link, address verification, email invites) switch on with it.
    fn enabled(&self) -> bool;
    /// Sends one message. Must not block for long: queue and return.
    fn send(&self, mail: Mail) -> Result<(), String>;
    /// [`send`](Self::send) for a message that belongs to organisation `org`:
    /// a mailer that queues keeps it with that organisation. The default
    /// ignores the organisation.
    fn send_in(&self, _org: &str, mail: Mail) -> Result<(), String> {
        self.send(mail)
    }
    /// For a mailer that keeps its queue in the organisation's own storage:
    /// checks and counts `mail`, and returns the payload of the `mail_send`
    /// job that holds it, for the caller to queue in a write of its own (so
    /// the message and the state it announces commit together). A mailer
    /// that does not queue returns `None`, and the caller uses
    /// [`send_in`](Self::send_in) inside that write instead.
    fn queue_payload(&self, _org: &str, _mail: &Mail) -> Result<Option<serde_json::Value>, String> {
        Ok(None)
    }
    /// Delivers one queued message now and reports the outcome: what the
    /// scheduler's `mail_send` job calls. An error starting with
    /// `permanent` is not retried. Mailers that do not queue keep the
    /// default.
    fn deliver<'a>(
        &'a self,
        _mail: &'a Mail,
    ) -> parla_server_ext::BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err("permanent: this mailer does not deliver queued mail".to_owned()) })
    }
}

/// The default: no mail.
pub struct NoopMailer;

impl Mailer for NoopMailer {
    fn enabled(&self) -> bool {
        false
    }
    fn send(&self, _mail: Mail) -> Result<(), String> {
        Err("email is not configured".into())
    }
}

/// Keeps what was sent, for tests.
#[derive(Default)]
pub struct CapturingMailer {
    sent: Mutex<Vec<Mail>>,
}

impl CapturingMailer {
    fn guard(&self) -> MutexGuard<'_, Vec<Mail>> {
        self.sent.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn sent(&self) -> Vec<Mail> {
        self.guard().clone()
    }

    pub fn take(&self) -> Vec<Mail> {
        std::mem::take(&mut *self.guard())
    }
}

impl Mailer for CapturingMailer {
    fn enabled(&self) -> bool {
        true
    }
    fn send(&self, mail: Mail) -> Result<(), String> {
        self.guard().push(mail);
        Ok(())
    }
}
