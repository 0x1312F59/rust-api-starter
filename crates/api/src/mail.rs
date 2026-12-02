//! [`Mailer`] implementations: SMTP (lettre), log and in-memory.

use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Context;
use application::{EmailMessage, Mailer};
use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, header::ContentType},
    transport::smtp::authentication::Credentials,
};

use crate::config::{MailConfig, MailDriver, SmtpTls};

/// Builds the mailer selected by `mail.driver`.
pub fn build(cfg: &MailConfig) -> anyhow::Result<Arc<dyn Mailer>> {
    Ok(match cfg.driver {
        MailDriver::Log => Arc::new(LogMailer),
        MailDriver::Memory => Arc::new(MemoryMailer::global().clone()),
        MailDriver::Smtp => Arc::new(SmtpMailer::new(cfg)?),
    })
}

/// Logs each message instead of sending it. Links in development emails can
/// be copied from the log.
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, m: &EmailMessage) -> Result<(), String> {
        tracing::info!(to = %m.to, subject = %m.subject, body = %m.text, "email (log driver, not sent)");
        Ok(())
    }
}

/// Collects messages in memory. All instances share one process-wide outbox,
/// so tests can read what any worker delivered.
#[derive(Clone, Default)]
pub struct MemoryMailer {
    sent: Arc<Mutex<Vec<EmailMessage>>>,
}

impl MemoryMailer {
    pub fn global() -> &'static MemoryMailer {
        static OUTBOX: OnceLock<MemoryMailer> = OnceLock::new();
        OUTBOX.get_or_init(MemoryMailer::default)
    }

    /// Messages sent to `to`, oldest first.
    pub fn sent_to(&self, to: &str) -> Vec<EmailMessage> {
        self.sent
            .lock()
            .map(|v| v.iter().filter(|m| m.to == to).cloned().collect())
            .unwrap_or_default()
    }
}

#[async_trait]
impl Mailer for MemoryMailer {
    async fn send(&self, m: &EmailMessage) -> Result<(), String> {
        self.sent
            .lock()
            .map_err(|_| "outbox lock poisoned".to_owned())?
            .push(m.clone());
        Ok(())
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpMailer {
    pub fn new(cfg: &MailConfig) -> anyhow::Result<Self> {
        let smtp = &cfg.smtp;
        let mut builder = match smtp.tls {
            SmtpTls::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host)?,
            SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host)?,
            SmtpTls::None => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&smtp.host),
        }
        .port(smtp.port)
        .timeout(Some(std::time::Duration::from_secs(smtp.timeout_secs)));
        if let (Some(user), Some(pass)) = (&smtp.username, &smtp.password) {
            builder = builder.credentials(Credentials::new(user.clone(), pass.clone()));
        }
        Ok(Self {
            transport: builder.build(),
            from: cfg
                .from
                .parse()
                .context("mail.from is not a valid mailbox")?,
        })
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, m: &EmailMessage) -> Result<(), String> {
        let message = Message::builder()
            .from(self.from.clone())
            .to(m.to.parse().map_err(|e| format!("bad recipient: {e}"))?)
            .subject(&m.subject)
            .header(ContentType::TEXT_PLAIN)
            .body(m.text.clone())
            .map_err(|e| format!("building message: {e}"))?;
        self.transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(|e| format!("smtp: {e}"))
    }
}
