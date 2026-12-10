//! 802.1X sign-in on a wired connection, as NetworkManager's `802-1x`
//! section stores it.

use super::types::{Secret, ServerCheck};
use enzui_shell::i18n::tr;

/// The outer EAP method.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Eap {
    #[default]
    Peap,
    Ttls,
    /// A client certificate instead of a password.
    Tls,
}

impl Eap {
    pub const ALL: [Self; 3] = [Self::Peap, Self::Ttls, Self::Tls];

    pub fn nm(self) -> &'static str {
        match self {
            Self::Peap => "peap",
            Self::Ttls => "ttls",
            Self::Tls => "tls",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Peap => "PEAP",
            Self::Ttls => "TTLS",
            Self::Tls => "TLS",
        }
    }
}

/// The inner sign-in that PEAP and TTLS carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InnerAuth {
    #[default]
    Mschapv2,
    /// Plain password inside the tunnel; TTLS only.
    Pap,
}

impl InnerAuth {
    pub fn nm(self) -> &'static str {
        match self {
            Self::Mschapv2 => "mschapv2",
            Self::Pap => "pap",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mschapv2 => "MSCHAPv2",
            Self::Pap => "PAP",
        }
    }

    /// The inner methods `eap` accepts; PEAP servers do not offer PAP.
    pub fn offered(eap: Eap) -> &'static [Self] {
        match eap {
            Eap::Peap => &[Self::Mschapv2],
            Eap::Ttls => &[Self::Mschapv2, Self::Pap],
            Eap::Tls => &[],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wired8021x {
    pub eap: Eap,
    pub inner: InnerAuth,
    pub identity: String,
    /// The outer identity sent before the tunnel is up; empty sends the
    /// real one.
    pub anonymous_identity: String,
    pub server: ServerCheck,
    /// TLS: the client certificate and its private key, by full path.
    pub client_cert: String,
    pub private_key: String,
}

/// The form field a validation error belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Identity,
    AnonymousIdentity,
    Password,
    Domain,
    Authority,
    ClientCert,
    PrivateKey,
}

fn text(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn file(path: &str) -> bool {
    let path = std::path::Path::new(path);
    !path.as_os_str().is_empty()
        && !path.to_string_lossy().chars().any(char::is_control)
        && path.is_absolute()
        && path.is_file()
}

/// A domain the server certificate must name, or `None` when it is not one.
fn domain(value: &str) -> Option<String> {
    let value = value.trim();
    ((1..=253).contains(&value.len())
        && !value.starts_with(['-', '.'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
    .then(|| value.to_owned())
}

/// `ca-cert`, `client-cert` and `private-key` come back as `file://` URIs
/// from newer NetworkManager releases.
fn path_value(value: &str) -> String {
    value.strip_prefix("file://").unwrap_or(value).to_owned()
}

impl Wired8021x {
    /// Checks the form and returns the `802-1x` settings to store. A secret
    /// is required unless `keep_secret`: the profile already holds one for
    /// the same method.
    pub fn settings(
        &self,
        secret: Option<&Secret>,
        keep_secret: bool,
    ) -> Result<Vec<(&'static str, String)>, (Field, String)> {
        let identity = self.identity.trim();
        if !text(identity, 128) {
            return Err((Field::Identity, tr("shell-enter-your-username").into()));
        }
        let anonymous = self.anonymous_identity.trim();
        if !anonymous.is_empty() && !text(anonymous, 128) {
            return Err((
                Field::AnonymousIdentity,
                tr("shell-wired-anonymous-identity-invalid").into(),
            ));
        }
        let secret = secret.map(|s| s.0.as_str()).filter(|s| !s.is_empty());
        if secret.is_some_and(|s| s.chars().any(char::is_control)) {
            return Err((
                Field::Password,
                tr("shell-the-password-cannot-contain-line-breaks").into(),
            ));
        }
        if self.eap != Eap::Tls && secret.is_none() && !keep_secret {
            return Err((Field::Password, tr("shell-enter-your-password").into()));
        }
        let mut settings = vec![
            ("802-1x.eap", self.eap.nm().to_owned()),
            ("802-1x.identity", identity.to_owned()),
            ("802-1x.anonymous-identity", anonymous.to_owned()),
        ];
        match self.eap {
            Eap::Tls => {
                if !file(self.client_cert.trim()) {
                    return Err((
                        Field::ClientCert,
                        tr("shell-that-certificate-file-does-not-exist").into(),
                    ));
                }
                if !file(self.private_key.trim()) {
                    return Err((
                        Field::PrivateKey,
                        tr("shell-wired-private-key-missing").into(),
                    ));
                }
                settings.extend([
                    ("802-1x.phase2-auth", String::new()),
                    ("802-1x.client-cert", self.client_cert.trim().to_owned()),
                    ("802-1x.private-key", self.private_key.trim().to_owned()),
                ]);
                // An unencrypted key has no password to ask for. A kept key
                // keeps its flags: a stored unencrypted key would otherwise
                // start asking for a password it does not have.
                if secret.is_some() {
                    settings.push(("802-1x.private-key-password-flags", "0".into()));
                } else if !keep_secret {
                    settings.push(("802-1x.private-key-password-flags", "4".into()));
                }
            }
            eap => {
                let inner = if InnerAuth::offered(eap).contains(&self.inner) {
                    self.inner
                } else {
                    InnerAuth::Mschapv2
                };
                settings.extend([
                    ("802-1x.phase2-auth", inner.nm().to_owned()),
                    ("802-1x.client-cert", String::new()),
                    ("802-1x.private-key", String::new()),
                    ("802-1x.password-flags", "0".into()),
                ]);
            }
        }
        match &self.server {
            ServerCheck::Domain(name) => {
                let name = domain(name).ok_or_else(|| {
                    (Field::Domain, String::from(tr("shell-enter-the-sign-in-server-domain")))
                })?;
                settings.extend([
                    ("802-1x.ca-cert", String::new()),
                    ("802-1x.system-ca-certs", "yes".into()),
                    ("802-1x.domain-suffix-match", name),
                ]);
            }
            ServerCheck::Authority { file: path, domain: name } => {
                if !file(path.trim()) {
                    return Err((
                        Field::Authority,
                        tr("shell-that-certificate-file-does-not-exist").into(),
                    ));
                }
                let name = if name.trim().is_empty() {
                    String::new()
                } else {
                    domain(name).ok_or_else(|| {
                        (Field::Domain, String::from(tr("shell-enter-the-sign-in-server-domain")))
                    })?
                };
                settings.extend([
                    ("802-1x.ca-cert", path.trim().to_owned()),
                    ("802-1x.system-ca-certs", "no".into()),
                    ("802-1x.domain-suffix-match", name),
                ]);
            }
            ServerCheck::Unchecked => settings.extend([
                ("802-1x.ca-cert", String::new()),
                ("802-1x.system-ca-certs", "no".into()),
                ("802-1x.domain-suffix-match", String::new()),
            ]),
        }
        Ok(settings)
    }

    /// The `passwd-file` lines NetworkManager reads during activation, so
    /// the secret never reaches a command line. NetworkManager keeps it in
    /// the system-owned profile, as it does for enterprise Wi-Fi.
    pub fn secrets(&self, secret: &Secret) -> String {
        let key = if self.eap == Eap::Tls {
            "802-1x.private-key-password"
        } else {
            "802-1x.password"
        };
        format!(
            "802-1x.identity:{}\n{key}:{}\n",
            self.identity.trim(),
            secret.0
        )
    }

    /// Reads a profile's `802-1x` section from `nmcli -t` key and value
    /// pairs; `None` when the profile has no EAP method set.
    pub fn from_fields<'a>(fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        let mut security = Self::default();
        let mut eap = None;
        let (mut system_ca, mut authority, mut name) = (false, String::new(), String::new());
        for (key, value) in fields {
            let value = value.trim();
            let value = if value == "--" { "" } else { value };
            match key {
                "802-1x.eap" => {
                    eap = value.split(',').find_map(|method| match method.trim() {
                        "peap" => Some(Eap::Peap),
                        "ttls" => Some(Eap::Ttls),
                        "tls" => Some(Eap::Tls),
                        _ => None,
                    });
                }
                "802-1x.identity" => value.clone_into(&mut security.identity),
                "802-1x.anonymous-identity" => value.clone_into(&mut security.anonymous_identity),
                "802-1x.phase2-auth" | "802-1x.phase2-autheap" if value == "pap" => {
                    security.inner = InnerAuth::Pap;
                }
                "802-1x.ca-cert" => authority = path_value(value),
                "802-1x.system-ca-certs" => system_ca = value == "yes",
                "802-1x.domain-suffix-match" => value.clone_into(&mut name),
                "802-1x.client-cert" => security.client_cert = path_value(value),
                "802-1x.private-key" => security.private_key = path_value(value),
                _ => {}
            }
        }
        security.eap = eap?;
        security.server = if !authority.is_empty() {
            ServerCheck::Authority {
                file: authority,
                domain: name,
            }
        } else if system_ca || !name.is_empty() {
            ServerCheck::Domain(name)
        } else {
            ServerCheck::Unchecked
        };
        Some(security)
    }

    /// The method and account, as the connection's row shows them.
    pub fn summary(&self) -> String {
        if self.identity.is_empty() {
            self.eap.label().to_owned()
        } else {
            format!("{} · {}", self.eap.label(), self.identity)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peap() -> Wired8021x {
        Wired8021x {
            identity: " alice@example.org ".into(),
            server: ServerCheck::Domain("radius.example.org".into()),
            ..Wired8021x::default()
        }
    }

    fn get<'a>(settings: &'a [(&str, String)], key: &str) -> &'a str {
        settings
            .iter()
            .find(|(k, _)| *k == key)
            .map_or_else(|| panic!("{key} is missing"), |(_, v)| v.as_str())
    }

    #[test]
    fn peap_and_ttls_store_the_inner_method_and_check_the_server() {
        let password = Secret("correct horse".into());
        let settings = peap().settings(Some(&password), false).unwrap();
        assert_eq!(get(&settings, "802-1x.eap"), "peap");
        assert_eq!(get(&settings, "802-1x.identity"), "alice@example.org");
        assert_eq!(get(&settings, "802-1x.phase2-auth"), "mschapv2");
        assert_eq!(get(&settings, "802-1x.system-ca-certs"), "yes");
        assert_eq!(get(&settings, "802-1x.domain-suffix-match"), "radius.example.org");
        assert_eq!(get(&settings, "802-1x.password-flags"), "0");
        assert!(
            settings.iter().all(|(_, v)| !v.contains("correct horse")),
            "the password stays out of the command line"
        );
        // PEAP does not carry PAP; TTLS does.
        let pap = Wired8021x { inner: InnerAuth::Pap, ..peap() };
        let settings = pap.settings(Some(&password), false).unwrap();
        assert_eq!(get(&settings, "802-1x.phase2-auth"), "mschapv2");
        let ttls = Wired8021x { eap: Eap::Ttls, ..pap };
        let settings = ttls.settings(Some(&password), false).unwrap();
        assert_eq!(get(&settings, "802-1x.eap"), "ttls");
        assert_eq!(get(&settings, "802-1x.phase2-auth"), "pap");
        assert_eq!(
            ttls.secrets(&password),
            "802-1x.identity:alice@example.org\n802-1x.password:correct horse\n"
        );
    }

    #[test]
    fn a_saved_password_is_kept_when_left_empty() {
        assert_eq!(peap().settings(None, false).unwrap_err().0, Field::Password);
        assert!(peap().settings(None, true).is_ok());
        let broken = Secret("two\nlines".into());
        assert_eq!(peap().settings(Some(&broken), false).unwrap_err().0, Field::Password);
    }

    #[test]
    fn tls_needs_existing_certificate_and_key_files() {
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("client.pem");
        let key = dir.path().join("client.key");
        let ca = dir.path().join("ca.pem");
        for path in [&cert, &key, &ca] {
            std::fs::write(path, "-----BEGIN-----\n").unwrap();
        }
        let tls = Wired8021x {
            eap: Eap::Tls,
            identity: "host/pc1".into(),
            server: ServerCheck::Authority {
                file: ca.display().to_string(),
                domain: String::new(),
            },
            client_cert: cert.display().to_string(),
            private_key: "/nonexistent/client.key".into(),
            ..Wired8021x::default()
        };
        assert_eq!(tls.settings(None, false).unwrap_err().0, Field::PrivateKey);
        let tls = Wired8021x { private_key: key.display().to_string(), ..tls };
        let settings = tls.settings(None, false).unwrap();
        assert_eq!(get(&settings, "802-1x.eap"), "tls");
        assert_eq!(get(&settings, "802-1x.client-cert"), cert.display().to_string());
        assert_eq!(get(&settings, "802-1x.ca-cert"), ca.display().to_string());
        assert_eq!(get(&settings, "802-1x.system-ca-certs"), "no");
        assert_eq!(get(&settings, "802-1x.private-key-password-flags"), "4");
        let kept = tls.settings(None, true).unwrap();
        assert!(kept.iter().all(|(k, _)| *k != "802-1x.private-key-password-flags"));
        let key_password = Secret("pin".into());
        let settings = tls.settings(Some(&key_password), false).unwrap();
        assert_eq!(get(&settings, "802-1x.private-key-password-flags"), "0");
        assert_eq!(
            tls.secrets(&key_password),
            "802-1x.identity:host/pc1\n802-1x.private-key-password:pin\n"
        );
        let missing_cert = Wired8021x { client_cert: "relative.pem".into(), ..tls };
        assert_eq!(missing_cert.settings(None, false).unwrap_err().0, Field::ClientCert);
    }

    #[test]
    fn each_mistake_is_reported_on_its_own_field() {
        let password = Secret("pw".into());
        let cases = [
            (Wired8021x { identity: " ".into(), ..peap() }, Field::Identity),
            (
                Wired8021x { anonymous_identity: "a\tb".into(), ..peap() },
                Field::AnonymousIdentity,
            ),
            (
                Wired8021x { server: ServerCheck::Domain("-bad".into()), ..peap() },
                Field::Domain,
            ),
            (
                Wired8021x {
                    server: ServerCheck::Authority { file: "/nonexistent/ca.pem".into(), domain: String::new() },
                    ..peap()
                },
                Field::Authority,
            ),
        ];
        for (input, field) in cases {
            assert_eq!(input.settings(Some(&password), false).unwrap_err().0, field, "{input:?}");
        }
        let unchecked = Wired8021x { server: ServerCheck::Unchecked, ..peap() };
        let settings = unchecked.settings(Some(&password), false).unwrap();
        assert_eq!(get(&settings, "802-1x.system-ca-certs"), "no");
        assert_eq!(get(&settings, "802-1x.ca-cert"), "");
    }

    #[test]
    fn a_stored_profile_reads_back_into_the_form() {
        let read = Wired8021x::from_fields([
            ("802-1x.eap", "ttls"),
            ("802-1x.identity", "alice"),
            ("802-1x.anonymous-identity", "anonymous@example.org"),
            ("802-1x.phase2-auth", "pap"),
            ("802-1x.ca-cert", "file:///etc/ssl/corp-ca.pem"),
            ("802-1x.system-ca-certs", "no"),
            ("802-1x.domain-suffix-match", "example.org"),
            ("802-1x.client-cert", "--"),
        ])
        .unwrap();
        assert_eq!(read.eap, Eap::Ttls);
        assert_eq!(read.inner, InnerAuth::Pap);
        assert_eq!(read.anonymous_identity, "anonymous@example.org");
        assert_eq!(
            read.server,
            ServerCheck::Authority { file: "/etc/ssl/corp-ca.pem".into(), domain: "example.org".into() }
        );
        assert_eq!(read.client_cert, "");
        assert_eq!(read.summary(), "TTLS · alice");
        assert!(Wired8021x::from_fields([("802-1x.eap", ""), ("802-1x.identity", "x")]).is_none());
        let unchecked = Wired8021x::from_fields([("802-1x.eap", "peap"), ("802-1x.system-ca-certs", "no")]);
        assert_eq!(unchecked.unwrap().server, ServerCheck::Unchecked);
    }
}
