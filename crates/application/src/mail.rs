//! Outgoing email: the [`Mailer`] port and the messages this app sends.
//!
//! Services never call a mailer directly. They enqueue an `email.send` job
//! (see [`crate::jobs`]) so a slow or failing SMTP server neither delays the
//! request nor loses the email: the worker retries with backoff.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailMessage {
    pub to: String,
    pub subject: String,
    pub text: String,
}

/// Delivers one message. Implementations live in the API crate (SMTP, log,
/// in-memory). Errors are strings because they only end up in `last_error`.
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, message: &EmailMessage) -> Result<(), String>;
}

pub(crate) fn verify_email(
    to: &str,
    name: &str,
    app: &str,
    link: &str,
    hours: i64,
) -> EmailMessage {
    EmailMessage {
        to: to.to_owned(),
        subject: format!("Verify your email for {app}"),
        text: format!(
            "Hi {name},\n\nConfirm your email address by opening this link:\n\n{link}\n\n\
             The link expires in {hours} hours. If you did not sign up, ignore this email.\n"
        ),
    }
}

pub(crate) fn reset_password(
    to: &str,
    name: &str,
    app: &str,
    link: &str,
    minutes: i64,
) -> EmailMessage {
    EmailMessage {
        to: to.to_owned(),
        subject: format!("Reset your {app} password"),
        text: format!(
            "Hi {name},\n\nSomeone asked to reset your password. To choose a new one, open:\n\n\
             {link}\n\nThe link expires in {minutes} minutes and works once. If it was not you, \
             ignore this email; your password stays the same.\n"
        ),
    }
}

pub(crate) fn password_changed(to: &str, name: &str, app: &str) -> EmailMessage {
    EmailMessage {
        to: to.to_owned(),
        subject: format!("Your {app} password was changed"),
        text: format!(
            "Hi {name},\n\nThe password of your account was just changed and your other \
             sessions were signed out. If this was not you, reset your password now.\n"
        ),
    }
}
