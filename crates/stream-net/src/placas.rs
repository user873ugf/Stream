//! Endereços deste PC que valem a pena oferecer à outra ponta: a rede da casa, o Tailscale e
//! outras VPNs, e IPv6. Os endereços vão cifrados e só para a pessoa aceita.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// Cada endereço abre um socket e uma thread: estes limites cobrem qualquer PC normal.
const MAX_IPV4: usize = 6;
const MAX_IPV6: usize = 4;

/// Placas que só existem dentro deste PC (contêineres e máquinas virtuais).
fn interna(nome: &str) -> bool {
    let nome = nome.to_lowercase();
    [
        "docker",
        "br-",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "lxc",
        "lxd",
        "cni",
        "flannel",
        "podman",
        "vethernet (default switch)",
        "vethernet (wsl",
        "awdl",
        "llw",
    ]
    .iter()
    .any(|p| nome.starts_with(p))
}

fn util(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() && !ip.is_multicast()
        }
        IpAddr::V6(ip) => {
            // fe80::/10 só vale com o número da placa, que não faz sentido na outra ponta.
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_unicast_link_local()
                && !ip.is_multicast()
                && ip.to_ipv4_mapped().is_none()
        }
    }
}

/// Endereço IPv4 da placa que sai para a internet, se houver rede.
///
/// "Conectar" um socket UDP não envia nada: só pergunta ao sistema qual placa seria usada.
pub fn ip_da_rede_local() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if util(&IpAddr::V4(ip)) => Some(ip),
        _ => None,
    }
}

/// Onde a sessão escuta: 127.0.0.1 (duas instâncias no mesmo PC), a placa principal e as
/// outras placas úteis.
pub fn ips_locais() -> Vec<IpAddr> {
    let mut ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
    ips.extend(ip_da_rede_local().map(IpAddr::V4));
    let placas = if_addrs::get_if_addrs().unwrap_or_default();
    escolher(ips, placas.iter().map(|p| (p.name.as_str(), p.ip())))
}

fn escolher<'a>(
    mut ips: Vec<IpAddr>,
    placas: impl Iterator<Item = (&'a str, IpAddr)>,
) -> Vec<IpAddr> {
    for (nome, ip) in placas {
        if interna(nome) || !util(&ip) || ips.contains(&ip) {
            continue;
        }
        let (quantos, maximo) = if ip.is_ipv4() {
            (ips.iter().filter(|i| i.is_ipv4()).count(), MAX_IPV4)
        } else {
            (ips.iter().filter(|i| i.is_ipv6()).count(), MAX_IPV6)
        };
        if quantos < maximo {
            ips.push(ip);
        }
    }
    ips
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn oferece_tailscale_e_ipv6_e_pula_o_que_nao_serve() {
        let placas = [
            ("lo", "127.0.0.1"),
            ("eth0", "192.168.0.10"),
            ("eth0", "fe80::1"),
            ("eth0", "2001:db8::10"),
            ("tailscale0", "100.101.102.103"),
            ("tailscale0", "fd7a:115c:a1e0::1"),
            ("docker0", "172.17.0.1"),
            ("eth1", "169.254.3.4"),
        ];
        let ips = escolher(
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            placas.iter().map(|(n, i)| (*n, i.parse().unwrap())),
        );
        let textos: Vec<String> = ips.iter().map(|i| i.to_string()).collect();
        assert_eq!(
            textos,
            [
                "127.0.0.1",
                "192.168.0.10",
                "2001:db8::10",
                "100.101.102.103",
                "fd7a:115c:a1e0::1"
            ]
        );
    }

    #[test]
    fn sempre_tem_o_proprio_pc() {
        assert!(ips_locais().contains(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
    }
}
