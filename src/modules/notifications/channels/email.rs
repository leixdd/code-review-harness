//! Email, over SMTP with TLS, by the `lettre` crate (decision 0046 says why
//! a crate): TLS from the first byte on port 465, else STARTTLS, which must
//! succeed before the password is sent. Without TLS only on this machine.
//! The message is plain text; no header has anything in it but our own
//! words, the checked repository name and the configured addresses. Its
//! `Message-ID` is the same in each try, by which many mail programs show a
//! repeat once, but none has to.

use super::{is_loopback, Answer, Channel, Env, Sending, Setup};
use crate::modules::notifications::words::{self, Message as Told};
use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::message::{Mailbox, Message};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::transport::smtp::Error;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use std::error::Error as _;
use std::time::Duration;
use uuid::Uuid;

const HOST: &str = "REVIEWER_NOTIFY_SMTP_HOST";
const PORT: &str = "REVIEWER_NOTIFY_SMTP_PORT";
const TLS: &str = "REVIEWER_NOTIFY_SMTP_TLS";
const USER: &str = "REVIEWER_NOTIFY_SMTP_USER";
const PASSWORD: &str = "REVIEWER_NOTIFY_SMTP_PASSWORD";
const FROM: &str = "REVIEWER_NOTIFY_EMAIL_FROM";
const TO: &str = "REVIEWER_NOTIFY_EMAIL_TO";
const MAX_CHARS: usize = 20_000;
/// For connecting and signing in, then for each step of sending; together
/// within `SEND_WITHIN`, or the try is one with no answer.
const STEP: Duration = Duration::from_secs(7);
const NO_GREETING: &str = "The mail server did not answer as one does: look at its port and REVIEWER_NOTIFY_SMTP_TLS.";
const NOT_SAFE: &str = "The connection to the mail server could not be made safe (TLS): look at its name, its port and REVIEWER_NOTIFY_SMTP_TLS.";
const MAX_RECEIVERS: usize = 20;

struct Ready {
    smtp: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    to: Vec<Mailbox>,
}

pub struct Email(Result<Ready, Setup>);

impl Email {
    pub fn from_env(env: &Env) -> Email {
        Email(ready(env))
    }
}

fn mailbox(name: &'static str, value: &str) -> Result<Mailbox, Setup> {
    value.trim().parse().map_err(|_| Setup::Wrong(name, "it is not an email address"))
}

fn ready(env: &Env) -> Result<Ready, Setup> {
    let [host, from, to] = env.all([HOST, FROM, TO])?;
    if host.contains(['/', '@', ' ']) || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err()) {
        return Err(Setup::Wrong(HOST, "it is only the server's name, as smtp.example.com"));
    }
    let port = match env.text(PORT)? {
        Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p > 0).ok_or(Setup::Wrong(PORT, "it is not a port"))?),
        None => None,
    };
    let from = mailbox(FROM, &from)?;
    let to = to.split(',').filter(|a| !a.trim().is_empty()).map(|a| mailbox(TO, a)).collect::<Result<Vec<_>, _>>()?;
    if to.is_empty() || to.len() > MAX_RECEIVERS {
        return Err(Setup::Wrong(TO, "it needs 1 to 20 addresses, with commas between them"));
    }
    let mode = env.text(TLS)?.unwrap_or_else(|| if port.is_some_and(|p| p != 465) { "starttls" } else { "implicit" }.into());
    let with = || TlsParameters::new(host.clone()).map_err(|_| Setup::Wrong(HOST, "no certificate can be checked for it"));
    let (tls, usual) = match mode.as_str() {
        "implicit" => (Tls::Wrapper(with()?), 465),
        "starttls" => (Tls::Required(with()?), 587),
        "off" if is_loopback(&host) => (Tls::None, 25),
        "off" => return Err(Setup::Wrong(TLS, "off is only for a mail server on this machine")),
        _ => return Err(Setup::Wrong(TLS, "it is implicit, starttls or off")),
    };
    // The name said to the mail server: the sender's domain, not this machine's.
    let hello = ClientId::Domain(from.email.domain().to_string());
    let mut smtp = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host.clone()).port(port.unwrap_or(usual)).tls(tls).timeout(Some(STEP)).hello_name(hello);
    match (env.text(USER)?, env.text(PASSWORD)?) {
        (Some(user), Some(password)) => smtp = smtp.credentials(Credentials::new(user, password)),
        (None, None) => {}
        (Some(_), None) => return Err(Setup::Missing(vec![PASSWORD])),
        (None, Some(_)) => return Err(Setup::Missing(vec![USER])),
    }
    Ok(Ready { smtp: smtp.build(), from, to })
}

fn mail(from: &Mailbox, to: &[Mailbox], id: Uuid, told: &Told) -> Option<Message> {
    let mut mail = Message::builder().from(from.clone()).subject(words::subject(told)).message_id(Some(format!("<{id}@{}>", from.email.domain())));
    // For programs that would answer it: nobody wrote this.
    if let Ok(name) = HeaderName::new_from_ascii("Auto-Submitted".into()) {
        mail = mail.raw_header(HeaderValue::new(name, "auto-generated".into()));
    }
    mail = to.iter().fold(mail, |m, a| m.to(a.clone()));
    mail.header(ContentType::TEXT_PLAIN).body(words::text(told, MAX_CHARS, |t| t.chars().count())).ok()
}

fn why(code: u16) -> &'static str {
    match code {
        530 | 534 | 535 | 538 => "The mail server did not accept the user name or password: many providers need an app password here.",
        550..=554 => "The mail server refused the sender or a receiver: look at REVIEWER_NOTIFY_EMAIL_FROM and REVIEWER_NOTIFY_EMAIL_TO.",
        _ => "The mail server refused the message.",
    }
}

/// A certificate or a handshake that is not right comes as an I/O error of
/// this kind, under `lettre`'s "Connection error".
fn tls_broke(e: &Error) -> bool {
    let mut under = e.source();
    while let Some(s) = under {
        if s.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::InvalidData) {
            return true;
        }
        under = s.source();
    }
    false
}

fn answer(e: &Error) -> Answer {
    let code = e.status().map(u16::from);
    match code {
        Some(c) if e.is_permanent() => Answer::Refused(code, why(c)),
        Some(_) => Answer::Later(code, None, "The mail server asked to try again later."),
        None if e.is_tls() || tls_broke(e) => Answer::Later(None, None, NOT_SAFE),
        None if e.is_client() => Answer::Refused(None, "The mail server does not offer what is needed (TLS, or this way to sign in): look at its port and REVIEWER_NOTIFY_SMTP_TLS."),
        // `lettre` has no question for this kind: it begins its words with it.
        None if e.to_string().starts_with("Connection error") => Answer::Later(None, None, "The mail server could not be reached: look at its name and port, and at what this server may connect to."),
        None => Answer::Unknown("The mail server did not answer to the end, so the mail may have been sent."),
    }
}

impl Channel for Email {
    fn name(&self) -> &'static str {
        "email"
    }
    fn label(&self) -> &'static str {
        "Email"
    }
    fn setup(&self) -> Setup {
        self.0.as_ref().err().cloned().unwrap_or(Setup::Ready)
    }
    fn knows_repeats(&self) -> bool {
        false
    }
    fn send<'a>(&'a self, id: Uuid, message: &'a Told) -> Sending<'a> {
        Box::pin(async move {
            let Ok(r) = &self.0 else { return Answer::Refused(None, "Email is not set up.") };
            let Some(mail) = mail(&r.from, &r.to, id, message) else { return Answer::Refused(None, "The mail could not be written: this is a fault of the reviewer.") };
            // Connecting, TLS and the sign-in first, on their own: what fails
            // there has certainly sent nothing.
            match tokio::time::timeout(STEP, r.smtp.test_connection()).await {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => return Answer::Later(None, None, "The mail server answered, and is not ready for mail."),
                Ok(Err(e)) => {
                    return match answer(&e) {
                        Answer::Unknown(_) => Answer::Later(None, None, NO_GREETING),
                        known => known,
                    }
                }
                Err(_) => return Answer::Later(None, None, NO_GREETING),
            }
            match r.smtp.send(mail).await {
                Ok(_) => Answer::Taken,
                Err(e) => answer(&e),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::env;
    use super::*;

    const HAS: [(&str, &str); 3] = [(HOST, "smtp.example.com"), (FROM, "Reviewer <reviewer@example.com>"), (TO, "a@example.com, b@example.com")];

    fn with(more: &[(&'static str, &'static str)]) -> Setup {
        env(&HAS.iter().chain(more).copied().collect::<Vec<_>>()).get("email").unwrap().setup()
    }

    #[test]
    fn tls_is_never_off_but_on_this_machine_and_a_password_needs_its_user() {
        assert_eq!((with(&[]), with(&[(PORT, "587")]), with(&[(TLS, "starttls")])), (Setup::Ready, Setup::Ready, Setup::Ready));
        assert!(matches!(with(&[(TLS, "off")]), Setup::Wrong(TLS, _)) && matches!(with(&[(TLS, "maybe")]), Setup::Wrong(TLS, _)));
        assert_eq!(with(&[(TLS, "off"), (HOST, "127.0.0.1")]), Setup::Ready);
        assert_eq!((with(&[(USER, "u")]), with(&[(PASSWORD, "p")])), (Setup::Missing(vec![PASSWORD]), Setup::Missing(vec![USER])));
        for bad in ["a@example.com\nBcc: x@evil.example", "not an address", ", ,"] {
            assert!(matches!(with(&[(TO, bad)]), Setup::Wrong(TO, _)), "{bad}");
        }
        assert!(matches!(with(&[(HOST, "smtps://x")]), Setup::Wrong(HOST, _)) && matches!(with(&[(PORT, "0")]), Setup::Wrong(PORT, _)));
    }

    #[test]
    fn a_mail_has_one_id_in_every_try_and_no_header_of_anybody_elses() {
        let told = words::tests::hostile();
        let id = Uuid::from_u128(7);
        let text = String::from_utf8(mail(&"r@example.com".parse().unwrap(), &["a@example.com".parse().unwrap()], id, &told).unwrap().formatted()).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("Message-ID: <{id}@example.com>")) && head.contains("Auto-Submitted: auto-generated"), "{head}");
        let names: Vec<&str> = head.lines().filter(|l| !l.starts_with(' ')).filter_map(|l| l.split(':').next()).collect();
        assert_eq!(names.iter().filter(|n| ["Bcc", "X-Evil"].contains(n)).count(), 0, "{head}");
        assert!(!body.is_empty());
    }
}
