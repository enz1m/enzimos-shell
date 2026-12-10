//! A connection's IPv6 addressing as NetworkManager stores it.

use enzui_shell::i18n::tr;
use std::net::Ipv6Addr;

/// NetworkManager's `ipv6.method`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ipv6Method {
    /// Router advertisements, with DHCPv6 when the network asks for it.
    #[default]
    Automatic,
    Manual,
    /// Only the link-local address: no routed IPv6.
    LinkLocal,
    Disabled,
}

impl Ipv6Method {
    pub const ALL: [Self; 4] = [Self::Automatic, Self::Manual, Self::LinkLocal, Self::Disabled];

    pub fn nm(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::Manual => "manual",
            Self::LinkLocal => "link-local",
            Self::Disabled => "disabled",
        }
    }

    /// `dhcp` (DHCPv6 only) reads as automatic and `ignore` (left to other
    /// tools) as disabled: Settings offers neither.
    pub fn from_nm(value: &str) -> Self {
        match value {
            "manual" => Self::Manual,
            "link-local" => Self::LinkLocal,
            "disabled" | "ignore" => Self::Disabled,
            _ => Self::Automatic,
        }
    }

    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Automatic => "shell-ipv6-automatic",
            Self::Manual => "shell-ipv6-manual",
            Self::LinkLocal => "shell-ipv6-link-local",
            Self::Disabled => "shell-ipv6-disabled",
        })
    }
}

/// The settings of a profile's `ipv6` section that Settings edits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ipv6 {
    pub method: Ipv6Method,
    /// Addresses with their prefix length, as in `2001:db8::20/64`.
    pub addresses: Vec<String>,
    /// Empty for a network without a router.
    pub gateway: String,
    /// The profile's own IPv6 DNS servers.
    pub dns: Vec<String>,
}

/// The form field a validation error belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ipv6Field {
    Addresses,
    Gateway,
    Dns,
}

pub(super) const MAX_ADDRESSES: usize = 8;
pub(super) const MAX_DNS: usize = 4;

/// Splits a typed list on commas, spaces and line breaks.
pub fn split_list(text: &str) -> Vec<String> {
    text.split([',', ' ', '\n', ';'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

fn unicast(ip: Ipv6Addr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && !ip.is_loopback()
}

fn address(text: &str) -> Result<(Ipv6Addr, u8), String> {
    let Some((ip, prefix)) = text.split_once('/') else {
        return Err(tr("shell-ipv6-write-the-address-with-its-prefix").into());
    };
    let ip: Ipv6Addr = ip
        .trim()
        .parse()
        .ok()
        .filter(|ip| unicast(*ip))
        .ok_or_else(|| enzui_shell::tr!("shell-is-not-an-ipv6-address", "arg0" => ip.trim().to_owned()))?;
    let prefix: u8 = prefix
        .trim()
        .parse()
        .ok()
        .filter(|p| (1..=128).contains(p))
        .ok_or_else(|| tr("shell-ipv6-the-prefix-is-a-number-from-1-to-128"))?;
    Ok((ip, prefix))
}

impl Ipv6 {
    /// Checks a manual configuration and returns its canonical form; the
    /// other methods carry no addresses, gateway or DNS servers of their own.
    pub fn validated(&self) -> Result<Self, (Ipv6Field, String)> {
        if self.method != Ipv6Method::Manual {
            return Ok(Self {
                method: self.method,
                ..Self::default()
            });
        }
        if self.addresses.is_empty() {
            return Err((
                Ipv6Field::Addresses,
                tr("shell-ipv6-enter-at-least-one-address").into(),
            ));
        }
        if self.addresses.len() > MAX_ADDRESSES {
            return Err((
                Ipv6Field::Addresses,
                tr("shell-ipv6-at-most-eight-addresses").into(),
            ));
        }
        let mut addresses = Vec::new();
        for text in &self.addresses {
            let (ip, prefix) = address(text).map_err(|e| (Ipv6Field::Addresses, e))?;
            let canonical = format!("{ip}/{prefix}");
            if !addresses.contains(&canonical) {
                addresses.push(canonical);
            }
        }
        let gateway = self.gateway.trim();
        let gateway = if gateway.is_empty() {
            String::new()
        } else {
            let ip: Ipv6Addr = gateway.parse().ok().filter(|ip| unicast(*ip)).ok_or_else(|| {
                (
                    Ipv6Field::Gateway,
                    enzui_shell::tr!("shell-is-not-an-ipv6-address", "arg0" => gateway.to_owned()),
                )
            })?;
            // A router often answers on its link-local address, so the
            // gateway need not share a prefix with the addresses.
            if addresses.iter().any(|a| a.starts_with(&format!("{ip}/"))) {
                return Err((
                    Ipv6Field::Gateway,
                    tr("shell-ipv6-the-gateway-cannot-be-this-computer").into(),
                ));
            }
            ip.to_string()
        };
        if self.dns.len() > MAX_DNS {
            return Err((Ipv6Field::Dns, tr("shell-ipv6-at-most-four-dns-servers").into()));
        }
        let mut dns = Vec::new();
        for server in &self.dns {
            let ip: Ipv6Addr = server.trim().parse().ok().filter(|ip| unicast(*ip)).ok_or_else(|| {
                (
                    Ipv6Field::Dns,
                    enzui_shell::tr!("shell-is-not-an-ipv6-address", "arg0" => server.trim().to_owned()),
                )
            })?;
            dns.push(ip.to_string());
        }
        Ok(Self {
            method: Ipv6Method::Manual,
            addresses,
            gateway,
            dns,
        })
    }

    /// The `nmcli connection modify` arguments that store this
    /// configuration. Leaving manual addressing clears the addresses and
    /// gateway, which NetworkManager refuses to keep with other methods.
    pub fn nm_settings(&self) -> Vec<(&'static str, String)> {
        let mut settings = vec![
            ("ipv6.method", self.method.nm().to_owned()),
            ("ipv6.addresses", self.addresses.join(",")),
            ("ipv6.gateway", self.gateway.clone()),
        ];
        if self.method == Ipv6Method::Manual {
            settings.push(("ipv6.dns", self.dns.join(",")));
        }
        settings
    }

    /// How the row under the connection describes the configuration.
    pub fn summary(&self) -> String {
        match (self.method, self.addresses.first()) {
            (Ipv6Method::Manual, Some(address)) if self.gateway.is_empty() => {
                enzui_shell::tr!("shell-manual", "arg0" => address.clone())
            }
            (Ipv6Method::Manual, Some(address)) => {
                enzui_shell::tr!("shell-manual-via", "arg0" => address.clone(), "arg1" => self.gateway.clone())
            }
            (method, _) => method.label().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manual(addresses: &[&str], gateway: &str, dns: &[&str]) -> Ipv6 {
        Ipv6 {
            method: Ipv6Method::Manual,
            addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
            gateway: gateway.into(),
            dns: dns.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    #[test]
    fn a_manual_configuration_is_stored_in_canonical_form() {
        let valid = manual(
            &["2001:0db8:0000::0020/64", "fd00::5/48", "2001:db8::20/64"],
            "fe80::1",
            &["2001:4860:4860::8888"],
        )
        .validated()
        .unwrap();
        assert_eq!(valid.addresses, ["2001:db8::20/64", "fd00::5/48"]);
        assert_eq!(valid.gateway, "fe80::1");
        assert_eq!(
            valid.nm_settings(),
            [
                ("ipv6.method", "manual".to_owned()),
                ("ipv6.addresses", "2001:db8::20/64,fd00::5/48".to_owned()),
                ("ipv6.gateway", "fe80::1".to_owned()),
                ("ipv6.dns", "2001:4860:4860::8888".to_owned()),
            ]
        );
    }

    #[test]
    fn each_mistake_is_reported_on_its_own_field() {
        let cases = [
            (manual(&[], "", &[]), Ipv6Field::Addresses),
            (manual(&["2001:db8::20"], "", &[]), Ipv6Field::Addresses),
            (manual(&["2001:db8::20/0"], "", &[]), Ipv6Field::Addresses),
            (manual(&["2001:db8::20/129"], "", &[]), Ipv6Field::Addresses),
            (manual(&["192.168.1.2/24"], "", &[]), Ipv6Field::Addresses),
            (manual(&["ff02::1/64"], "", &[]), Ipv6Field::Addresses),
            (manual(&["::/64"], "", &[]), Ipv6Field::Addresses),
            (manual(&["2001:db8::20/64"], "2001:db8::zz", &[]), Ipv6Field::Gateway),
            (manual(&["2001:db8::20/64"], "2001:db8::20", &[]), Ipv6Field::Gateway),
            (manual(&["2001:db8::20/64"], "", &["1.1.1.1"]), Ipv6Field::Dns),
            (
                manual(&["2001:db8::20/64"], "", &["2001:db8::1", "2001:db8::2", "2001:db8::3", "2001:db8::4", "2001:db8::5"]),
                Ipv6Field::Dns,
            ),
        ];
        for (input, field) in cases {
            let (got, message) = input.validated().unwrap_err();
            assert_eq!(got, field, "{input:?}");
            assert!(!message.is_empty());
        }
        let nine: Vec<String> = (1..=9).map(|n| format!("2001:db8::{n}/64")).collect();
        let too_many = Ipv6 { addresses: nine, ..manual(&[], "", &[]) };
        assert_eq!(too_many.validated().unwrap_err().0, Ipv6Field::Addresses);
    }

    #[test]
    fn other_methods_clear_manual_addressing_and_keep_the_dns_row() {
        let mut automatic = manual(&["2001:db8::20/64"], "fe80::1", &["2001:db8::53"]);
        automatic.method = Ipv6Method::LinkLocal;
        let valid = automatic.validated().unwrap();
        assert_eq!(
            valid.nm_settings(),
            [
                ("ipv6.method", "link-local".to_owned()),
                ("ipv6.addresses", String::new()),
                ("ipv6.gateway", String::new()),
            ]
        );
    }

    #[test]
    fn networkmanager_methods_map_to_the_offered_choices() {
        for method in Ipv6Method::ALL {
            assert_eq!(Ipv6Method::from_nm(method.nm()), method);
        }
        assert_eq!(Ipv6Method::from_nm("dhcp"), Ipv6Method::Automatic);
        assert_eq!(Ipv6Method::from_nm("ignore"), Ipv6Method::Disabled);
        assert_eq!(
            split_list("2001:db8::1/64, fd00::1/64\n fd00::2/64"),
            ["2001:db8::1/64", "fd00::1/64", "fd00::2/64"]
        );
    }
}
