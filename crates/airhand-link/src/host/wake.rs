//! Wake-on-LAN is local to an authenticated host. Never accept a destination IP or packet from the wire.
use airhand_proto::signal::WakeNetwork;
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, UdpSocket};

pub(super) struct Adapter {
    pub network: WakeNetwork,
    ip: Ipv4Addr,
    broadcast: Ipv4Addr,
}

fn mac(s: &str) -> Option<[u8; 6]> {
    let mut fields = s.split([':', '-']);
    let mut bytes = [0; 6];
    for byte in &mut bytes {
        *byte = u8::from_str_radix(fields.next()?, 16).ok()?;
    }
    (fields.next().is_none() && bytes != [0; 6] && bytes[0] & 1 == 0).then_some(bytes)
}

fn fingerprint(gateway: [u8; 6], address: Ipv4Addr, mask: Ipv4Addr) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"airhand/wol/1");
    digest.update(gateway);
    digest.update((address & mask).octets());
    digest.update(mask.octets());
    digest.finalize().into()
}

#[cfg(target_os = "windows")]
fn adapters() -> String {
    use std::os::windows::process::CommandExt;
    // Static script, no interpolated device names or input from the signaling server.
    std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command",r#"
        $ErrorActionPreference = 'SilentlyContinue'
        Get-NetAdapter -Physical | Where-Object Status -eq Up | ForEach-Object {
            $a = $_
            $r = Get-NetRoute -AddressFamily IPv4 -InterfaceIndex $a.ifIndex -DestinationPrefix '0.0.0.0/0' | Sort-Object RouteMetric | Select-Object -First 1
            if ($r) {
                $n = Get-NetNeighbor -InterfaceIndex $a.ifIndex -IPAddress $r.NextHop | Select-Object -First 1
                $m = '-'
                if ((Get-NetAdapterPowerManagement -Name $a.Name).WakeOnMagicPacket -eq 'Enabled') { $m = $a.MacAddress }
                if ($n.LinkLayerAddress) { Write-Output "$($a.ifIndex) $($n.LinkLayerAddress) $m" }
            }
        }"#]).output().ok().map(|o|String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn output(path: &str, args: &[&str]) -> String {
    std::process::Command::new(path)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn interface(name: &str) -> Option<([u8; 6], Option<[u8; 6]>)> {
    use std::fs::read_to_string;
    let path = format!("/sys/class/net/{name}");
    if !std::path::Path::new(&path).join("device").exists() {
        return None;
    }
    let gateway = read_to_string("/proc/net/route")
        .ok()?
        .lines()
        .find_map(|line| {
            let mut f = line.split_whitespace();
            if f.next()? != name || f.next()? != "00000000" {
                return None;
            }
            Some(Ipv4Addr::from(u32::from_str_radix(f.next()?, 16).ok()?.to_le_bytes()).to_string())
        })?;
    let router = read_to_string("/proc/net/arp")
        .ok()?
        .lines()
        .find_map(|line| {
            let f: Vec<_> = line.split_whitespace().collect();
            if *f.first()? != gateway || *f.get(5)? != name {
                return None;
            }
            mac(f.get(3)?)
        })?;
    let own = output("/usr/sbin/ethtool", &[name])
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Wake-on:"))
        .any(|v| v.contains('g'))
        .then(|| mac(read_to_string(format!("{path}/address")).ok()?.trim()))
        .flatten();
    Some((router, own))
}

#[cfg(target_os = "macos")]
fn interface(name: &str) -> Option<([u8; 6], Option<[u8; 6]>)> {
    if !name.starts_with("en") {
        return None;
    }
    let route = output("/sbin/route", &["-n", "get", "-ifscope", name, "default"]);
    let gateway = route
        .lines()
        .find_map(|l| l.trim().strip_prefix("gateway:"))?
        .trim()
        .parse::<Ipv4Addr>()
        .ok()?;
    let arp = output("/usr/sbin/arp", &["-n", &gateway.to_string()]);
    if !arp.contains(&format!(" on {name} ")) {
        return None;
    }
    let router = mac(arp.split_once(" at ")?.1.split_whitespace().next()?)?;
    let power = output("/usr/bin/pmset", &["-g"]);
    let config = output("/sbin/ifconfig", &["-m", name]);
    let own = if power
        .lines()
        .any(|l| l.split_whitespace().take(2).eq(["womp", "1"]))
        && config.contains("WOL_MAGIC")
    {
        config
            .lines()
            .find_map(|l| mac(l.trim().strip_prefix("ether ")?.split_whitespace().next()?))
    } else {
        None
    };
    Some((router, own))
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(super) fn discover() -> Vec<Adapter> {
    #[cfg(target_os = "windows")]
    let adapters = adapters();
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| {
            if !iface.is_oper_up()
                || iface.is_p2p()
                || crate::bypass::is_tun_iface_name(&iface.name)
                || crate::bypass::is_virtual_non_uplink_name(&iface.name)
            {
                return None;
            }
            let if_addrs::IfAddr::V4(v) = iface.addr else {
                return None;
            };
            if !v.ip.is_private() || v.prefixlen > 30 {
                return None;
            }
            #[cfg(target_os = "windows")]
            let (gateway, own) = adapters.lines().find_map(|line| {
                let mut f = line.split_whitespace();
                if f.next()?.parse::<u32>().ok()? != iface.index? {
                    return None;
                }
                Some((mac(f.next()?)?, mac(f.next()?)))
            })?;
            #[cfg(not(target_os = "windows"))]
            let (gateway, own) = interface(&iface.name)?;
            Some(Adapter {
                network: WakeNetwork {
                    lan: fingerprint(gateway, v.ip, v.netmask),
                    mac: own,
                },
                ip: v.ip,
                broadcast: v.ip | !v.netmask,
            })
        })
        .take(8)
        .collect()
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub(super) fn discover() -> Vec<Adapter> {
    Vec::new()
}

fn packet(mac: [u8; 6]) -> [u8; 102] {
    let mut bytes = [255; 102];
    for block in bytes[6..].chunks_exact_mut(6) {
        block.copy_from_slice(&mac);
    }
    bytes
}

pub(super) fn send(target: &WakeNetwork, adapters: &[Adapter]) -> bool {
    let Some(mac) = target.mac.filter(|_| target.valid()) else {
        return false;
    };
    adapters
        .iter()
        .filter(|a| a.network.lan == target.lan)
        .any(|a| {
            UdpSocket::bind((a.ip, 0))
                .and_then(|socket| {
                    socket.set_broadcast(true)?;
                    socket.send_to(&packet(mac), (a.broadcast, 9))
                })
                .is_ok_and(|n| n == 102)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn magic_packet_and_rejections() {
        let address = mac("02-AB-01-02-03-04").unwrap();
        let data = packet(address);
        assert_eq!(data[..6], [255; 6]);
        assert_eq!(data[6..], address.repeat(16));
        assert!(mac("ff:ff:ff:ff:ff:ff").is_none());
        assert!(mac("00:00:00:00:00:00").is_none());
        assert!(!send(
            &WakeNetwork {
                lan: [1; 32],
                mac: Some(address)
            },
            &[]
        ));
    }
    #[test]
    fn same_private_prefix_is_not_enough() {
        let key = |gw, sub, ip| {
            fingerprint(
                [gw; 6],
                Ipv4Addr::new(192, 168, sub, ip),
                Ipv4Addr::new(255, 255, 255, 0),
            )
        };
        assert_eq!(key(2, 1, 3), key(2, 1, 4));
        assert_ne!(key(2, 1, 3), key(4, 1, 3));
        assert_ne!(key(2, 1, 3), key(2, 2, 3));
    }
}
