//! Coarse 3-tier network isolation capability (`NetCap`: `Offline` / `LanOnly` / `InternetOnly`)
//! and fail-closed Ethernet/IPv4/IPv6/ARP packet classification for Badger OS.
//!
//! Directly implements `docs/ARCHITECTURE.md` Section 7.4:
//! - [`NetScope::Offline`] (default): denies all TX and RX traffic unconditionally.
//! - [`NetScope::LanOnly`]: permits only private/link-local LAN peers (RFC 1918, RFC 3927,
//!   RFC 6598, IPv6 ULA/link-local, and LAN ARP); blocks all public internet destinations.
//! - [`NetScope::InternetOnly`]: permits only public routable internet peers; strictly blocks
//!   private LAN, loopback, link-local, CGNAT, ARP, and IPv4-mapped IPv6 (`::ffff:0:0/96`)
//!   encapsulating non-public IPv4 addresses—neutralizing DNS-rebinding attacks against local
//!   routers and LAN devices.

use core::fmt;

/// Minimum Ethernet II frame size without FCS (14-byte header).
pub const ETH_HEADER_LEN: usize = 14;
/// Maximum standard Ethernet II frame size without FCS (14-byte header + 1500-byte MTU).
pub const ETH_MAX_FRAME_LEN: usize = 1514;

/// EtherType for IPv4 (`0x0800`).
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// EtherType for ARP (`0x0806`).
pub const ETHERTYPE_ARP: u16 = 0x0806;
/// EtherType for IPv6 (`0x86DD`).
pub const ETHERTYPE_IPV6: u16 = 0x86dd;

const IPV4_MIN_HEADER_LEN: usize = 20;
const IPV6_HEADER_LEN: usize = 40;
const ARP_IPV4_LEN: usize = 28;

/// Coarse 3-tier network reachability scope (zero per-domain firewall lists).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetScope {
    /// Default: zero network reachability for local tools, editors, and decoders.
    #[default]
    Offline,
    /// Restricted strictly to private local IP ranges; cannot phone home to the internet.
    LanOnly,
    /// Permits public internet traffic while blocking private/loopback/link-local IP ranges.
    InternetOnly,
}

impl fmt::Display for NetScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline => f.write_str("Offline"),
            Self::LanOnly => f.write_str("LAN-Only"),
            Self::InternetOnly => f.write_str("Internet-Only"),
        }
    }
}

/// Unforgeable network capability value object enforcing monotonic attenuation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetCap {
    scope: NetScope,
}

impl NetCap {
    /// Code-free primary constructor binding `scope`.
    #[must_use]
    pub const fn new(scope: NetScope) -> Self {
        Self { scope }
    }

    /// Default zero-authority offline capability.
    #[must_use]
    pub const fn offline() -> Self {
        Self::new(NetScope::Offline)
    }

    /// LAN-only capability (private local IP ranges only).
    #[must_use]
    pub const fn lan_only() -> Self {
        Self::new(NetScope::LanOnly)
    }

    /// Internet-only capability (public internet only; LAN/loopback blocked).
    #[must_use]
    pub const fn internet_only() -> Self {
        Self::new(NetScope::InternetOnly)
    }

    /// Returns the active [`NetScope`].
    #[must_use]
    pub const fn scope(self) -> NetScope {
        self.scope
    }

    /// Monotonically attenuates `self` to `target`.
    ///
    /// Permits identity (`self.scope == target`) or revocation (`target == NetScope::Offline`).
    /// Rejects any lateral switch (`LanOnly <-> InternetOnly`) or escalation from `Offline`.
    #[must_use]
    pub const fn attenuate(self, target: NetScope) -> Option<Self> {
        match (self.scope, target) {
            (NetScope::Offline, NetScope::Offline) => Some(Self::offline()),
            (NetScope::LanOnly, NetScope::LanOnly) => Some(Self::lan_only()),
            (NetScope::InternetOnly, NetScope::InternetOnly) => Some(Self::internet_only()),
            (_, NetScope::Offline) => Some(Self::offline()),
            _ => None,
        }
    }
}

/// Security classification of an IPv4 or IPv6 address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpClass {
    /// RFC 1918 (`10/8`, `172.16/12`, `192.168/16`), RFC 6598 (`100.64/10`), or IPv6 ULA (`fc00::/7`).
    PrivateLan,
    /// RFC 3927 (`169.254/16`) or IPv6 link-local (`fe80::/10`).
    LinkLocal,
    /// Loopback (`127.0.0.0/8`, `::1`).
    Loopback,
    /// Globally routable public internet address.
    PublicInternet,
    /// Broadcast, multicast, documentation, unspecified, or reserved address.
    NonRoutable,
}

/// Immutable IPv4 address value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4Addr([u8; 4]);

impl Ipv4Addr {
    /// Primary constructor from 4 network-order octets.
    #[must_use]
    pub const fn new(a: u8, b: u8, c: u8, d: u8) -> Self {
        Self([a, b, c, d])
    }

    /// Secondary constructor from a 4-byte slice.
    #[must_use]
    pub const fn from_octets(octets: [u8; 4]) -> Self {
        Self(octets)
    }

    /// Network-order octets.
    #[must_use]
    pub const fn octets(self) -> [u8; 4] {
        self.0
    }

    /// Classifies this IPv4 address according to IANA / RFC special-purpose registries.
    #[must_use]
    pub const fn classify(self) -> IpClass {
        let [a, b, c, d] = self.0;
        // 0.0.0.0/8 ("this network" / unspecified)
        if a == 0 {
            return IpClass::NonRoutable;
        }
        // 127.0.0.0/8 (loopback)
        if a == 127 {
            return IpClass::Loopback;
        }
        // 10.0.0.0/8 (RFC 1918 private)
        if a == 10 {
            return IpClass::PrivateLan;
        }
        // 172.16.0.0/12 (RFC 1918 private)
        if a == 172 && (b & 0xf0) == 16 {
            return IpClass::PrivateLan;
        }
        // 192.168.0.0/16 (RFC 1918 private)
        if a == 192 && b == 168 {
            return IpClass::PrivateLan;
        }
        // 100.64.0.0/10 (RFC 6598 Shared Address Space / CGNAT)
        if a == 100 && (b & 0xc0) == 64 {
            return IpClass::PrivateLan;
        }
        // 169.254.0.0/16 (RFC 3927 link-local, including cloud metadata 169.254.169.254)
        if a == 169 && b == 254 {
            return IpClass::LinkLocal;
        }
        // 192.0.0.0/24 (IETF protocol assignments) & 192.0.2.0/24 (TEST-NET-1)
        if a == 192 && b == 0 && (c == 0 || c == 2) {
            return IpClass::NonRoutable;
        }
        // 198.18.0.0/15 (benchmarking) & 198.51.100.0/24 (TEST-NET-2)
        if a == 198 && ((b & 0xfe) == 18 || (b == 51 && c == 100)) {
            return IpClass::NonRoutable;
        }
        // 203.0.113.0/24 (TEST-NET-3)
        if a == 203 && b == 0 && c == 113 {
            return IpClass::NonRoutable;
        }
        // 224.0.0.0/4 (multicast), 240.0.0.0/4 (reserved), 255.255.255.255 (broadcast)
        if a >= 224 || (a == 255 && b == 255 && c == 255 && d == 255) {
            return IpClass::NonRoutable;
        }
        IpClass::PublicInternet
    }
}

/// Immutable IPv6 address value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv6Addr([u8; 16]);

impl Ipv6Addr {
    /// Primary constructor from 16 network-order bytes.
    #[must_use]
    pub const fn from_octets(octets: [u8; 16]) -> Self {
        Self(octets)
    }

    /// Network-order bytes.
    #[must_use]
    pub const fn octets(self) -> [u8; 16] {
        self.0
    }

    /// Classifies this IPv6 address, unwrapping IPv4-mapped IPv6 (`::ffff:0:0/96`) so attackers
    /// cannot bypass `InternetOnly` LAN restrictions via `::ffff:192.168.1.1`.
    #[must_use]
    pub const fn classify(self) -> IpClass {
        let o = self.0;
        // Check :: (unspecified) and ::1 (loopback)
        let prefix_zero = o[0] == 0
            && o[1] == 0
            && o[2] == 0
            && o[3] == 0
            && o[4] == 0
            && o[5] == 0
            && o[6] == 0
            && o[7] == 0
            && o[8] == 0
            && o[9] == 0;
        if prefix_zero && o[10] == 0 && o[11] == 0 && o[12] == 0 && o[13] == 0 && o[14] == 0 {
            if o[15] == 0 {
                return IpClass::NonRoutable;
            }
            if o[15] == 1 {
                return IpClass::Loopback;
            }
        }
        // IPv4-mapped IPv6 (::ffff:a.b.c.d) -> delegate to IPv4 classification!
        if prefix_zero && o[10] == 0xff && o[11] == 0xff {
            return Ipv4Addr::new(o[12], o[13], o[14], o[15]).classify();
        }
        // Unique Local Address fc00::/7 (RFC 4193)
        if (o[0] & 0xfe) == 0xfc {
            return IpClass::PrivateLan;
        }
        // Link-local unicast fe80::/10 (RFC 4291)
        if o[0] == 0xfe && (o[1] & 0xc0) == 0x80 {
            return IpClass::LinkLocal;
        }
        // Multicast ff00::/8
        if o[0] == 0xff {
            return IpClass::NonRoutable;
        }
        // Documentation 2001:db8::/32 (RFC 3849)
        if o[0] == 0x20 && o[1] == 0x01 && o[2] == 0x0d && o[3] == 0xb8 {
            return IpClass::NonRoutable;
        }
        // Global Unicast 2000::/3
        if (o[0] & 0xe0) == 0x20 {
            return IpClass::PublicInternet;
        }
        IpClass::NonRoutable
    }
}

/// Specific reason a frame was denied by a [`NetPolicy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetDenyReason {
    /// Process holds [`NetScope::Offline`] (no network reachability).
    OfflineScope,
    /// Frame is shorter than a valid Ethernet/IP/ARP header or exceeds MTU.
    MalformedFrame,
    /// EtherType is not IPv4, IPv6, or ARP (fail-closed; blocks VLAN tag smuggling).
    UnsupportedEtherType(u16),
    /// ARP is forbidden under [`NetScope::InternetOnly`] to prevent LAN probing/spoofing.
    ArpForbiddenInInternetScope,
    /// Peer address class violates the active [`NetScope`] (e.g., LAN peer under `InternetOnly`
    /// or public internet peer under `LanOnly`).
    ScopeViolation { scope: NetScope, class: IpClass },
}

impl fmt::Display for NetDenyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OfflineScope => f.write_str("network traffic denied: Offline NetCap"),
            Self::MalformedFrame => f.write_str("network traffic denied: malformed frame"),
            Self::UnsupportedEtherType(et) => {
                write!(f, "network traffic denied: unsupported EtherType {et:#06x}")
            }
            Self::ArpForbiddenInInternetScope => {
                f.write_str("network traffic denied: ARP forbidden under Internet-Only NetCap")
            }
            Self::ScopeViolation { scope, class } => write!(
                f,
                "network traffic denied: {class:?} peer forbidden under {scope} NetCap"
            ),
        }
    }
}

/// Decision returned by [`NetPolicy`] for an Ethernet frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetPolicyVerdict {
    /// Frame satisfies the active [`NetCap`] policy.
    Allow,
    /// Frame is blocked with a typed [`NetDenyReason`].
    Deny(NetDenyReason),
}

impl NetPolicyVerdict {
    /// Returns `true` if the verdict is [`NetPolicyVerdict::Allow`].
    #[must_use]
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// Minimal 2-method packet policy contract for TX and RX Ethernet frame inspection.
pub trait NetPolicy {
    /// Evaluates an outgoing Ethernet II frame (`dst_ip` is the remote peer).
    fn evaluate_tx(&mut self, frame: &[u8]) -> NetPolicyVerdict;

    /// Evaluates an incoming Ethernet II frame (`src_ip` is the remote peer).
    fn evaluate_rx(&mut self, frame: &[u8]) -> NetPolicyVerdict;
}

/// Concrete fail-closed [`NetPolicy`] enforcing a single [`NetCap`] scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetCapPolicy {
    cap: NetCap,
}

impl NetCapPolicy {
    /// Code-free primary constructor binding `cap`.
    #[must_use]
    pub const fn new(cap: NetCap) -> Self {
        Self { cap }
    }

    /// Returns the enforced [`NetCap`].
    #[must_use]
    pub const fn cap(self) -> NetCap {
        self.cap
    }

    /// Stateless evaluation helper for outgoing (`is_tx = true`) or incoming (`is_tx = false`) frames.
    #[must_use]
    pub fn evaluate(self, frame: &[u8], is_tx: bool) -> NetPolicyVerdict {
        let scope = self.cap.scope();
        if scope == NetScope::Offline {
            return NetPolicyVerdict::Deny(NetDenyReason::OfflineScope);
        }
        if frame.len() < ETH_HEADER_LEN || frame.len() > ETH_MAX_FRAME_LEN {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
        let payload = &frame[ETH_HEADER_LEN..];
        match ethertype {
            ETHERTYPE_IPV4 => Self::evaluate_ipv4(scope, payload, is_tx),
            ETHERTYPE_IPV6 => Self::evaluate_ipv6(scope, payload, is_tx),
            ETHERTYPE_ARP => Self::evaluate_arp(scope, payload, is_tx),
            other => NetPolicyVerdict::Deny(NetDenyReason::UnsupportedEtherType(other)),
        }
    }

    fn evaluate_ipv4(scope: NetScope, payload: &[u8], is_tx: bool) -> NetPolicyVerdict {
        if payload.len() < IPV4_MIN_HEADER_LEN {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let version = payload[0] >> 4;
        let ihl_bytes = usize::from(payload[0] & 0x0f) * 4;
        if version != 4 || ihl_bytes < IPV4_MIN_HEADER_LEN || payload.len() < ihl_bytes {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let peer = if is_tx {
            Ipv4Addr::new(payload[16], payload[17], payload[18], payload[19])
        } else {
            Ipv4Addr::new(payload[12], payload[13], payload[14], payload[15])
        };
        Self::check_ip_class(scope, peer.classify())
    }

    fn evaluate_ipv6(scope: NetScope, payload: &[u8], is_tx: bool) -> NetPolicyVerdict {
        if payload.len() < IPV6_HEADER_LEN {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let version = payload[0] >> 4;
        if version != 6 {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let offset = if is_tx { 24 } else { 8 };
        let mut octets = [0_u8; 16];
        octets.copy_from_slice(&payload[offset..offset + 16]);
        Self::check_ip_class(scope, Ipv6Addr::from_octets(octets).classify())
    }

    fn evaluate_arp(scope: NetScope, payload: &[u8], is_tx: bool) -> NetPolicyVerdict {
        if scope == NetScope::InternetOnly {
            return NetPolicyVerdict::Deny(NetDenyReason::ArpForbiddenInInternetScope);
        }
        if payload.len() < ARP_IPV4_LEN {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        // Require Ethernet (htype=1), IPv4 (ptype=0x0800), hlen=6, plen=4.
        let htype = u16::from_be_bytes([payload[0], payload[1]]);
        let ptype = u16::from_be_bytes([payload[2], payload[3]]);
        if htype != 1 || ptype != ETHERTYPE_IPV4 || payload[4] != 6 || payload[5] != 4 {
            return NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame);
        }
        let peer = if is_tx {
            // Target protocol address (tpa) at bytes 24..28
            Ipv4Addr::new(payload[24], payload[25], payload[26], payload[27])
        } else {
            // Sender protocol address (spa) at bytes 14..18
            Ipv4Addr::new(payload[14], payload[15], payload[16], payload[17])
        };
        Self::check_ip_class(scope, peer.classify())
    }

    const fn check_ip_class(scope: NetScope, class: IpClass) -> NetPolicyVerdict {
        match (scope, class) {
            (NetScope::Offline, _) => NetPolicyVerdict::Deny(NetDenyReason::OfflineScope),
            (NetScope::LanOnly, IpClass::PrivateLan | IpClass::LinkLocal)
            | (NetScope::InternetOnly, IpClass::PublicInternet) => NetPolicyVerdict::Allow,
            _ => NetPolicyVerdict::Deny(NetDenyReason::ScopeViolation { scope, class }),
        }
    }
}

impl NetPolicy for NetCapPolicy {
    fn evaluate_tx(&mut self, frame: &[u8]) -> NetPolicyVerdict {
        self.evaluate(frame, true)
    }

    fn evaluate_rx(&mut self, frame: &[u8]) -> NetPolicyVerdict {
        self.evaluate(frame, false)
    }
}

/// Composable [`NetPolicy`] decorator tracking allowed and denied packet counts.
pub struct CountedNetPolicy<P> {
    origin: P,
    allowed: u64,
    denied: u64,
}

impl<P> CountedNetPolicy<P> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self {
            origin,
            allowed: 0,
            denied: 0,
        }
    }

    /// Total frames allowed through this policy.
    #[must_use]
    pub const fn allowed(&self) -> u64 {
        self.allowed
    }

    /// Total frames denied by this policy.
    #[must_use]
    pub const fn denied(&self) -> u64 {
        self.denied
    }
}

impl<P: NetPolicy> NetPolicy for CountedNetPolicy<P> {
    fn evaluate_tx(&mut self, frame: &[u8]) -> NetPolicyVerdict {
        let verdict = self.origin.evaluate_tx(frame);
        if verdict.is_allowed() {
            self.allowed = self.allowed.saturating_add(1);
        } else {
            self.denied = self.denied.saturating_add(1);
        }
        verdict
    }

    fn evaluate_rx(&mut self, frame: &[u8]) -> NetPolicyVerdict {
        let verdict = self.origin.evaluate_rx(frame);
        if verdict.is_allowed() {
            self.allowed = self.allowed.saturating_add(1);
        } else {
            self.denied = self.denied.saturating_add(1);
        }
        verdict
    }
}

/// Helper building minimal valid IPv4/IPv6/ARP Ethernet II test frames without heap allocation.
#[cfg(test)]
pub(crate) mod test_frames {
    use super::*;

    pub(crate) fn ipv4_frame(src: Ipv4Addr, dst: Ipv4Addr) -> [u8; 34] {
        let mut frame = [0_u8; 34];
        frame[12] = (ETHERTYPE_IPV4 >> 8) as u8;
        frame[13] = ETHERTYPE_IPV4 as u8;
        frame[14] = 0x45; // IPv4, IHL=5 (20 bytes)
        frame[16] = 0;
        frame[17] = 20; // total length
        frame[26..30].copy_from_slice(&src.octets());
        frame[30..34].copy_from_slice(&dst.octets());
        frame
    }

    pub(crate) fn ipv6_frame(src: Ipv6Addr, dst: Ipv6Addr) -> [u8; 54] {
        let mut frame = [0_u8; 54];
        frame[12] = (ETHERTYPE_IPV6 >> 8) as u8;
        frame[13] = ETHERTYPE_IPV6 as u8;
        frame[14] = 0x60; // IPv6
        frame[22..38].copy_from_slice(&src.octets());
        frame[38..54].copy_from_slice(&dst.octets());
        frame
    }

    pub(crate) fn arp_frame(sender: Ipv4Addr, target: Ipv4Addr) -> [u8; 42] {
        let mut frame = [0_u8; 42];
        frame[12] = (ETHERTYPE_ARP >> 8) as u8;
        frame[13] = ETHERTYPE_ARP as u8;
        frame[14..16].copy_from_slice(&1_u16.to_be_bytes());
        frame[16..18].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        frame[18] = 6;
        frame[19] = 4;
        frame[20..22].copy_from_slice(&1_u16.to_be_bytes()); // ARP request
        frame[28..32].copy_from_slice(&sender.octets());
        frame[38..42].copy_from_slice(&target.octets());
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::test_frames::*;
    use super::*;

    #[test]
    fn netcap_attenuation_is_strictly_monotonic() {
        assert_eq!(
            NetCap::offline().attenuate(NetScope::Offline),
            Some(NetCap::offline())
        );
        assert_eq!(NetCap::offline().attenuate(NetScope::LanOnly), None);
        assert_eq!(NetCap::offline().attenuate(NetScope::InternetOnly), None);

        assert_eq!(
            NetCap::lan_only().attenuate(NetScope::Offline),
            Some(NetCap::offline())
        );
        assert_eq!(NetCap::lan_only().attenuate(NetScope::InternetOnly), None);

        assert_eq!(
            NetCap::internet_only().attenuate(NetScope::Offline),
            Some(NetCap::offline())
        );
        assert_eq!(NetCap::internet_only().attenuate(NetScope::LanOnly), None);
    }

    #[test]
    fn offline_scope_blocks_all_traffic() {
        let mut policy = CountedNetPolicy::new(NetCapPolicy::new(NetCap::offline()));
        let lan = ipv4_frame(Ipv4Addr::new(192, 168, 1, 2), Ipv4Addr::new(192, 168, 1, 1));
        let web = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(93, 184, 216, 34));

        assert_eq!(
            policy.evaluate_tx(&lan),
            NetPolicyVerdict::Deny(NetDenyReason::OfflineScope)
        );
        assert_eq!(
            policy.evaluate_rx(&web),
            NetPolicyVerdict::Deny(NetDenyReason::OfflineScope)
        );
        assert_eq!(policy.allowed(), 0);
        assert_eq!(policy.denied(), 2);
    }

    #[test]
    fn lan_only_permits_private_and_arp_while_blocking_public_internet() {
        let mut policy = NetCapPolicy::new(NetCap::lan_only());
        let lan_tx = ipv4_frame(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(192, 168, 1, 1));
        let link_local_tx =
            ipv4_frame(Ipv4Addr::new(169, 254, 1, 1), Ipv4Addr::new(169, 254, 1, 2));
        let web_tx = ipv4_frame(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(1, 1, 1, 1));
        let arp_lan = arp_frame(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(192, 168, 1, 1));

        assert_eq!(policy.evaluate_tx(&lan_tx), NetPolicyVerdict::Allow);
        assert_eq!(policy.evaluate_tx(&link_local_tx), NetPolicyVerdict::Allow);
        assert_eq!(policy.evaluate_tx(&arp_lan), NetPolicyVerdict::Allow);
        assert_eq!(
            policy.evaluate_tx(&web_tx),
            NetPolicyVerdict::Deny(NetDenyReason::ScopeViolation {
                scope: NetScope::LanOnly,
                class: IpClass::PublicInternet,
            })
        );
    }

    #[test]
    fn internet_only_blocks_lan_loopback_metadata_arp_and_ipv4_mapped_ipv6_rebinding() {
        let mut policy = NetCapPolicy::new(NetCap::internet_only());

        // Allowed: NATed local host talking to public internet
        let web_tx = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(93, 184, 216, 34));
        let web_rx = ipv4_frame(Ipv4Addr::new(93, 184, 216, 34), Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(policy.evaluate_tx(&web_tx), NetPolicyVerdict::Allow);
        assert_eq!(policy.evaluate_rx(&web_rx), NetPolicyVerdict::Allow);

        // Blocked: RFC 1918 router, loopback, cloud metadata 169.254.169.254, CGNAT, ARP
        let router = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(192, 168, 0, 1));
        let loopback = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(127, 0, 0, 1));
        let metadata = ipv4_frame(
            Ipv4Addr::new(10, 0, 2, 15),
            Ipv4Addr::new(169, 254, 169, 254),
        );
        let cgnat = ipv4_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(100, 64, 0, 1));
        let arp = arp_frame(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(10, 0, 2, 2));

        assert!(!policy.evaluate_tx(&router).is_allowed());
        assert!(!policy.evaluate_tx(&loopback).is_allowed());
        assert!(!policy.evaluate_tx(&metadata).is_allowed());
        assert!(!policy.evaluate_tx(&cgnat).is_allowed());
        assert_eq!(
            policy.evaluate_tx(&arp),
            NetPolicyVerdict::Deny(NetDenyReason::ArpForbiddenInInternetScope)
        );

        // Blocked: IPv4-mapped IPv6 DNS-rebinding bypass (::ffff:192.168.1.1)
        let mapped_lan =
            Ipv6Addr::from_octets([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 168, 1, 1]);
        let public_v6 = Ipv6Addr::from_octets([
            0x26, 0x06, 0x28, 0x00, 0x02, 0x20, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 1,
        ]);
        let rebind_frame = ipv6_frame(public_v6, mapped_lan);
        assert_eq!(
            policy.evaluate_tx(&rebind_frame),
            NetPolicyVerdict::Deny(NetDenyReason::ScopeViolation {
                scope: NetScope::InternetOnly,
                class: IpClass::PrivateLan,
            })
        );

        // Allowed: genuine IPv6 Global Unicast
        let good_v6 = ipv6_frame(public_v6, public_v6);
        assert_eq!(policy.evaluate_tx(&good_v6), NetPolicyVerdict::Allow);
    }

    #[test]
    fn policy_fails_closed_on_malformed_and_vlan_tagged_frames() {
        let mut policy = NetCapPolicy::new(NetCap::internet_only());
        assert_eq!(
            policy.evaluate_tx(&[0_u8; 8]),
            NetPolicyVerdict::Deny(NetDenyReason::MalformedFrame)
        );

        // 802.1Q VLAN tag (0x8100) must be rejected fail-closed
        let mut vlan = [0_u8; 38];
        vlan[12] = 0x81;
        vlan[13] = 0x00;
        assert_eq!(
            policy.evaluate_tx(&vlan),
            NetPolicyVerdict::Deny(NetDenyReason::UnsupportedEtherType(0x8100))
        );
    }
}
