//! The Assuan conversation of a GnuPG pinentry.
//!
//! gpg-agent starts the pinentry with a pipe on stdin and stdout, sets the
//! texts of the next dialog with `SET*` commands, and asks with `GETPIN`,
//! `CONFIRM` or `MESSAGE`. [`Session`] keeps those texts and turns each line
//! into a reply or a [`Request`] for the dialog; [`Session::answer`] encodes
//! the dialog's result.

use enzui_security::secret::SecretText;
use std::fmt::Write as _;

/// `GPG_ERR_CANCELED` from the pinentry error source.
const CANCELED: &str = "ERR 83886179 Operation cancelled <Pinentry>";
/// `GPG_ERR_NOT_CONFIRMED` from the pinentry error source.
const NOT_CONFIRMED: &str = "ERR 83886194 Not confirmed <Pinentry>";
/// `GPG_ERR_ASS_UNKNOWN_CMD` from the pinentry error source.
const UNKNOWN: &str = "ERR 83886355 Unknown IPC command <Pinentry>";
/// Longest line a client may send, as in libassuan.
pub const MAX_LINE: usize = 1000;

/// The texts gpg-agent set for the next dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Texts {
    pub title: Option<String>,
    pub description: Option<String>,
    pub prompt: Option<String>,
    pub error: Option<String>,
    pub ok: Option<String>,
    pub cancel: Option<String>,
    pub not_ok: Option<String>,
    /// Asks the passphrase twice; the label of the second field.
    pub repeat: Option<String>,
    pub repeat_error: Option<String>,
    pub key_info: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Passphrase,
    Confirm { one_button: bool },
    Message,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub kind: Kind,
    pub texts: Texts,
}

#[derive(Clone, Debug)]
pub enum Answer {
    Passphrase(SecretText),
    Confirmed,
    NotConfirmed,
    Cancelled,
}

/// What to do with one line from gpg-agent.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Reply(String),
    Ask(Box<Request>),
    /// Reply, then end the conversation.
    Bye(String),
}

#[derive(Default)]
pub struct Session {
    texts: Texts,
}

/// Undoes Assuan's percent escaping; `+` stays as it is, as in pinentry.
pub fn unescape(text: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(high << 4 | low);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Escapes a data line value: `%`, CR, LF and other control bytes.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '%' || (c as u32) < 0x20 {
            let _ = write!(out, "%{:02X}", c as u32);
        } else {
            out.push(c);
        }
    }
    out
}

fn text(argument: &str) -> Option<String> {
    let value = unescape(argument);
    (!value.is_empty()).then_some(value)
}

impl Session {
    pub fn handle(&mut self, line: &str) -> Step {
        let line = line.trim_end_matches(['\r', '\n']);
        let (command, argument) = line.split_once(' ').unwrap_or((line, ""));
        let ok = || Step::Reply("OK".into());
        match command.to_ascii_uppercase().as_str() {
            "" | "#" => Step::Reply(String::new()),
            "NOP" | "OPTION" | "SETQUALITYBAR" | "SETQUALITYBAR_TT" | "SETGENPIN"
            | "SETGENPIN_TT" | "SETTIMEOUT" | "CLEARPASSPHRASE" | "SETCONSTRAINTS" => ok(),
            "SETTITLE" => {
                self.texts.title = text(argument);
                ok()
            }
            "SETDESC" => {
                self.texts.description = text(argument);
                ok()
            }
            "SETPROMPT" => {
                self.texts.prompt = text(argument);
                ok()
            }
            "SETERROR" => {
                self.texts.error = text(argument);
                ok()
            }
            "SETOK" => {
                self.texts.ok = text(argument);
                ok()
            }
            "SETCANCEL" => {
                self.texts.cancel = text(argument);
                ok()
            }
            "SETNOTOK" => {
                self.texts.not_ok = text(argument);
                ok()
            }
            "SETREPEAT" => {
                self.texts.repeat = Some(unescape(argument));
                ok()
            }
            "SETREPEATERROR" => {
                self.texts.repeat_error = text(argument);
                ok()
            }
            "SETKEYINFO" => {
                self.texts.key_info = text(argument);
                ok()
            }
            "RESET" => {
                self.texts = Texts::default();
                ok()
            }
            "GETINFO" => match argument.trim() {
                "flavor" => Step::Reply("D enzui\nOK".into()),
                "version" => Step::Reply(format!("D {}\nOK", env!("CARGO_PKG_VERSION"))),
                "pid" => Step::Reply(format!("D {}\nOK", std::process::id())),
                "ttyinfo" => Step::Reply("D - - - - - - -\nOK".into()),
                _ => Step::Reply(UNKNOWN.into()),
            },
            "GETPIN" => Step::Ask(Box::new(self.take(Kind::Passphrase))),
            "CONFIRM" => Step::Ask(Box::new(self.take(Kind::Confirm {
                one_button: argument.trim() == "--one-button",
            }))),
            "MESSAGE" => Step::Ask(Box::new(self.take(Kind::Message))),
            "BYE" => Step::Bye("OK closing connection".into()),
            _ => Step::Reply(UNKNOWN.into()),
        }
    }

    /// The texts for one dialog. An error is shown once.
    fn take(&mut self, kind: Kind) -> Request {
        let texts = self.texts.clone();
        self.texts.error = None;
        Request { kind, texts }
    }

    /// The reply lines for a dialog's result.
    pub fn answer(request: &Request, answer: Answer) -> String {
        match (&request.kind, answer) {
            (Kind::Passphrase, Answer::Passphrase(passphrase)) => {
                let repeated = if request.texts.repeat.is_some() {
                    "S PIN_REPEATED\n"
                } else {
                    ""
                };
                format!("{repeated}D {}\nOK", escape(passphrase.expose_secret()))
            }
            (Kind::Confirm { .. } | Kind::Message, Answer::Confirmed) => "OK".into(),
            (Kind::Confirm { .. }, Answer::NotConfirmed) => NOT_CONFIRMED.into(),
            _ => CANCELED.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(session: &mut Session, line: &str) -> String {
        match session.handle(line) {
            Step::Reply(reply) => reply,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_passphrase_request_carries_its_texts_and_escapes_the_answer() {
        let mut session = Session::default();
        assert_eq!(reply(&mut session, "OPTION ttyname=/dev/pts/1"), "OK");
        assert_eq!(
            reply(
                &mut session,
                "SETDESC Please enter the passphrase for%0A\"Ada\""
            ),
            "OK"
        );
        assert_eq!(reply(&mut session, "SETPROMPT Passphrase:"), "OK");
        assert_eq!(
            reply(&mut session, "SETERROR Bad Passphrase (try 2 of 3)"),
            "OK"
        );
        let Step::Ask(request) = session.handle("GETPIN") else {
            panic!("no request");
        };
        assert_eq!(request.kind, Kind::Passphrase);
        assert_eq!(
            request.texts.description.as_deref(),
            Some("Please enter the passphrase for\n\"Ada\"")
        );
        assert_eq!(
            request.texts.error.as_deref(),
            Some("Bad Passphrase (try 2 of 3)")
        );
        let Step::Ask(again) = session.handle("GETPIN") else {
            panic!("no request");
        };
        assert_eq!(again.texts.error, None, "an error is shown once");
        assert_eq!(
            Session::answer(
                &request,
                Answer::Passphrase(SecretText::new("50% off\nnow".into()))
            ),
            "D 50%25 off%0Anow\nOK"
        );
        assert_eq!(
            Session::answer(&request, Answer::Cancelled),
            "ERR 83886179 Operation cancelled <Pinentry>"
        );
    }

    #[test]
    fn a_new_passphrase_is_reported_as_repeated() {
        let mut session = Session::default();
        assert_eq!(reply(&mut session, "SETREPEAT Repeat:"), "OK");
        let Step::Ask(request) = session.handle("GETPIN") else {
            panic!("no request");
        };
        assert_eq!(request.texts.repeat.as_deref(), Some("Repeat:"));
        assert_eq!(
            Session::answer(&request, Answer::Passphrase(SecretText::new("x".into()))),
            "S PIN_REPEATED\nD x\nOK"
        );
    }

    #[test]
    fn confirmations_messages_and_unknown_commands() {
        let mut session = Session::default();
        let Step::Ask(request) = session.handle("CONFIRM --one-button") else {
            panic!("no request");
        };
        assert_eq!(request.kind, Kind::Confirm { one_button: true });
        assert_eq!(Session::answer(&request, Answer::Confirmed), "OK");
        assert_eq!(
            Session::answer(&request, Answer::NotConfirmed),
            "ERR 83886194 Not confirmed <Pinentry>"
        );
        assert!(
            matches!(session.handle("MESSAGE"), Step::Ask(request) if request.kind == Kind::Message)
        );
        assert_eq!(reply(&mut session, "GETINFO flavor"), "D enzui\nOK");
        assert!(reply(&mut session, "FROBNICATE").starts_with("ERR 83886355"));
        assert_eq!(
            session.handle("BYE"),
            Step::Bye("OK closing connection".into())
        );
    }
}
