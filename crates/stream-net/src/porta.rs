//! Pede ao roteador para abrir uma porta para a conexão direta: UPnP, NAT-PMP e PCP.
//!
//! Tudo com prazo curto e em segundo plano: sem resposta do roteador, a conexão segue pelos
//! outros caminhos. A porta tem validade no roteador e é fechada quando a sessão acaba. Não
//! adianta se o provedor usar CGNAT (o endereço "de fora" do roteador ainda é interno).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use igd_next::{Gateway, PortMappingProtocol, SearchOptions};

use crate::encontro::cripto::aleatorio;
use crate::placas::ip_da_rede_local;
use crate::sessao::travar;
use crate::stun::publico;

/// Quanto tempo a porta fica aberta se o app cair sem fechar.
const VALIDADE_S: u32 = 2 * 60 * 60;
const PRAZO_DA_BUSCA: Duration = Duration::from_secs(2);
/// Quanto a abertura de uma sessão pode esperar pelo roteador.
const PRAZO_DA_ABERTURA: Duration = Duration::from_millis(1500);
/// Porta do NAT-PMP e do PCP no roteador.
const PORTA_PMP: u16 = 5351;

/// O roteador e o jeito de falar com ele.
#[derive(Clone)]
enum Jeito {
    Upnp(Box<Gateway>),
    Pcp(Ipv4Addr),
    NatPmp(Ipv4Addr),
}

/// Procura o roteador uma vez, em segundo plano, e abre portas por ele.
pub struct Roteador {
    jeito: Arc<Mutex<Busca>>,
}

enum Busca {
    Procurando(Receiver<Option<Jeito>>),
    Pronta(Option<Jeito>),
}

impl Roteador {
    pub fn procurar() -> Self {
        let (manda, recebe) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("roteador".into())
            .spawn(move || {
                let _ = manda.send(achar());
            });
        Self {
            jeito: Arc::new(Mutex::new(Busca::Procurando(recebe))),
        }
    }

    /// Abre no roteador uma porta para `local`. Devolve o endereço de fora, ou `None` se o
    /// roteador não deixar ou não responder a tempo.
    pub fn abrir(&self, local: SocketAddrV4) -> Option<PortaAberta> {
        let jeito = {
            let mut busca = travar(&self.jeito);
            if let Busca::Procurando(recebe) = &*busca {
                let achado = recebe.recv_timeout(PRAZO_DA_ABERTURA).ok()?;
                *busca = Busca::Pronta(achado);
            }
            match &*busca {
                Busca::Pronta(Some(jeito)) => jeito.clone(),
                _ => return None,
            }
        };
        let (manda, recebe) = mpsc::channel();
        std::thread::Builder::new()
            .name("porta".into())
            .spawn(move || {
                // Se a resposta chegar tarde demais, `send` falha e a porta fecha ao descartar.
                let _ = manda.send(pedir(jeito, local));
            })
            .ok()?;
        recebe.recv_timeout(PRAZO_DA_ABERTURA).ok()?
    }
}

/// Porta aberta no roteador. Fecha ao ser descartada.
pub struct PortaAberta {
    pub externo: SocketAddr,
    local: SocketAddrV4,
    jeito: Option<Jeito>,
    nonce: [u8; 12],
}

impl Drop for PortaAberta {
    fn drop(&mut self) {
        let Some(jeito) = self.jeito.take() else {
            return;
        };
        let (externa, local, nonce) = (self.externo.port(), self.local, self.nonce);
        // Numa thread: o roteador pode demorar e quem fecha a sessão não espera.
        let _ = std::thread::Builder::new()
            .name("fechar-porta".into())
            .spawn(move || match jeito {
                Jeito::Upnp(g) => {
                    let _ = g.remove_port(PortMappingProtocol::UDP, externa);
                }
                Jeito::Pcp(ip) => {
                    let _ = pcp(ip, local, &nonce, 0);
                }
                Jeito::NatPmp(ip) => {
                    let _ = conversar(ip, &pmp_mapear(local.port(), 0, 0), ler_pmp_porta);
                }
            });
    }
}

fn achar() -> Option<Jeito> {
    let local = ip_da_rede_local()?;
    // PCP e NAT-PMP respondem em milissegundos quando existem.
    for ip in possiveis_roteadores(local) {
        if conversar(ip, &[0, 0], ler_pmp_ip).is_some() {
            return Some(Jeito::NatPmp(ip));
        }
        if conversar(ip, &pcp_anunciar(local), |r| {
            (r.len() >= 24 && r[0] == 2).then_some(())
        })
        .is_some()
        {
            return Some(Jeito::Pcp(ip));
        }
    }
    let mut opcoes = SearchOptions::default();
    opcoes.bind_addr = SocketAddr::new(IpAddr::V4(local), 0);
    opcoes.timeout = Some(PRAZO_DA_BUSCA);
    let g = igd_next::search_gateway(opcoes).ok()?;
    // Só vale um roteador da própria rede: a resposta da busca é um anúncio sem prova.
    (!publico(&g.addr.ip())).then(|| Jeito::Upnp(Box::new(g)))
}

/// O roteador costuma ser o primeiro ou o último endereço da rede. No Linux a tabela de rotas
/// diz qual é.
fn possiveis_roteadores(local: Ipv4Addr) -> Vec<Ipv4Addr> {
    let [a, b, c, _] = local.octets();
    let mut ips = Vec::new();
    if let Ok(rotas) = std::fs::read_to_string("/proc/net/route") {
        ips.extend(rota_padrao(&rotas));
    }
    for ip in [Ipv4Addr::new(a, b, c, 1), Ipv4Addr::new(a, b, c, 254)] {
        if !ips.contains(&ip) && ip != local {
            ips.push(ip);
        }
    }
    ips.retain(|ip| !publico(&IpAddr::V4(*ip)));
    ips
}

/// Endereço da rota padrão em `/proc/net/route` (hexadecimal, na ordem do processador).
fn rota_padrao(rotas: &str) -> Option<Ipv4Addr> {
    rotas.lines().skip(1).find_map(|linha| {
        let campos: Vec<&str> = linha.split_whitespace().collect();
        if campos.get(1) != Some(&"00000000") {
            return None;
        }
        let ip = u32::from_str_radix(campos.get(2)?, 16).ok()?;
        (ip != 0).then(|| Ipv4Addr::from(ip.to_ne_bytes()))
    })
}

fn pedir(jeito: Jeito, local: SocketAddrV4) -> Option<PortaAberta> {
    let nonce = aleatorio();
    let externo = match &jeito {
        Jeito::Upnp(g) => {
            let ip = g.get_external_ip().ok()?;
            if !publico(&ip) {
                return None;
            }
            let destino = SocketAddr::V4(local);
            let abrir = |porta, validade| {
                g.add_port(PortMappingProtocol::UDP, porta, destino, validade, "Stream")
            };
            let porta = local.port();
            // Alguns roteadores só aceitam portas sem validade.
            abrir(porta, VALIDADE_S).or_else(|_| abrir(porta, 0)).ok()?;
            SocketAddr::new(ip, porta)
        }
        Jeito::Pcp(ip) => pcp(*ip, local, &nonce, VALIDADE_S)?,
        Jeito::NatPmp(ip) => {
            let fora = conversar(*ip, &[0, 0], ler_pmp_ip)?;
            let porta = conversar(
                *ip,
                &pmp_mapear(local.port(), local.port(), VALIDADE_S),
                ler_pmp_porta,
            )?;
            SocketAddr::new(IpAddr::V4(fora), porta)
        }
    };
    let porta = PortaAberta {
        externo,
        local,
        jeito: Some(jeito),
        nonce,
    };
    // Endereço "de fora" que ainda é interno (CGNAT): fecha a porta e desiste.
    publico(&externo.ip()).then_some(porta)
}

/// Pergunta e resposta por UDP com o roteador, com duas tentativas.
fn conversar<T>(ip: Ipv4Addr, pedido: &[u8], ler: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((ip, PORTA_PMP)).ok()?;
    let mut buffer = [0u8; 1100];
    for _ in 0..2 {
        socket.send(pedido).ok()?;
        let fim = Instant::now() + Duration::from_millis(250);
        loop {
            let resta = fim.saturating_duration_since(Instant::now());
            if resta.is_zero() {
                break;
            }
            socket.set_read_timeout(Some(resta)).ok()?;
            match socket.recv(&mut buffer) {
                Ok(n) => {
                    if let Some(r) = ler(&buffer[..n]) {
                        return Some(r);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => return None,
                Err(_) => break,
            }
        }
    }
    None
}

// NAT-PMP (RFC 6886).

fn ler_pmp_ip(r: &[u8]) -> Option<Ipv4Addr> {
    (r.len() >= 12 && r[..4] == [0, 128, 0, 0]).then(|| Ipv4Addr::new(r[8], r[9], r[10], r[11]))
}

fn pmp_mapear(interna: u16, externa: u16, validade: u32) -> [u8; 12] {
    let mut p = [0u8; 12];
    p[1] = 1; // UDP
    p[4..6].copy_from_slice(&interna.to_be_bytes());
    p[6..8].copy_from_slice(&externa.to_be_bytes());
    p[8..12].copy_from_slice(&validade.to_be_bytes());
    p
}

fn ler_pmp_porta(r: &[u8]) -> Option<u16> {
    (r.len() >= 16 && r[..4] == [0, 129, 0, 0]).then(|| u16::from_be_bytes([r[10], r[11]]))
}

// PCP (RFC 6887).

fn pcp_cabecalho(operacao: u8, validade: u32, cliente: Ipv4Addr) -> Vec<u8> {
    let mut p = vec![2, operacao, 0, 0];
    p.extend_from_slice(&validade.to_be_bytes());
    p.extend_from_slice(&cliente.to_ipv6_mapped().octets());
    p
}

fn pcp_anunciar(cliente: Ipv4Addr) -> Vec<u8> {
    pcp_cabecalho(0, 0, cliente)
}

fn pcp(ip: Ipv4Addr, local: SocketAddrV4, nonce: &[u8; 12], validade: u32) -> Option<SocketAddr> {
    let mut p = pcp_cabecalho(1, validade, *local.ip());
    p.extend_from_slice(nonce);
    p.extend_from_slice(&[17, 0, 0, 0]); // UDP
    p.extend_from_slice(&local.port().to_be_bytes());
    p.extend_from_slice(&local.port().to_be_bytes());
    p.extend_from_slice(&Ipv4Addr::UNSPECIFIED.to_ipv6_mapped().octets());
    conversar(ip, &p, |r| ler_pcp(r, nonce))
}

fn ler_pcp(r: &[u8], nonce: &[u8; 12]) -> Option<SocketAddr> {
    if r.len() < 60 || r[0] != 2 || r[1] != 0x81 || r[3] != 0 || &r[24..36] != nonce {
        return None;
    }
    let porta = u16::from_be_bytes([r[42], r[43]]);
    let ip: [u8; 16] = r[44..60].try_into().ok()?;
    let ip = std::net::Ipv6Addr::from(ip);
    let ip = ip.to_ipv4_mapped().map_or(IpAddr::V6(ip), IpAddr::V4);
    Some(SocketAddr::new(ip, porta))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_respostas_do_nat_pmp() {
        let ip = [0, 128, 0, 0, 0, 0, 0, 9, 203, 0, 113, 5];
        assert_eq!(ler_pmp_ip(&ip), Some(Ipv4Addr::new(203, 0, 113, 5)));
        assert_eq!(ler_pmp_ip(&ip[..11]), None);
        let mut porta = [0u8; 16];
        porta[1] = 129;
        porta[10..12].copy_from_slice(&4242u16.to_be_bytes());
        assert_eq!(ler_pmp_porta(&porta), Some(4242));
        porta[3] = 2; // recusado
        assert_eq!(ler_pmp_porta(&porta), None);
    }

    #[test]
    fn le_resposta_do_pcp_so_com_o_mesmo_numero() {
        let nonce = [7u8; 12];
        let mut r = vec![0u8; 60];
        r[0] = 2;
        r[1] = 0x81;
        r[24..36].copy_from_slice(&nonce);
        r[42..44].copy_from_slice(&5555u16.to_be_bytes());
        r[44..60].copy_from_slice(&Ipv4Addr::new(203, 0, 113, 5).to_ipv6_mapped().octets());
        assert_eq!(
            ler_pcp(&r, &nonce),
            Some("203.0.113.5:5555".parse().unwrap())
        );
        assert_eq!(ler_pcp(&r, &[8u8; 12]), None);
    }

    #[test]
    fn acha_a_rota_padrao() {
        let ip = u32::from_ne_bytes([192, 168, 0, 1]);
        let rotas = format!(
            "Iface\tDestination\tGateway\tFlags\n\
             eth0\t0000A8C0\t00000000\t0001\n\
             eth0\t00000000\t{ip:08X}\t0003\n"
        );
        assert_eq!(rota_padrao(&rotas), Some(Ipv4Addr::new(192, 168, 0, 1)));
        assert_eq!(rota_padrao("Iface\n"), None);
    }
}
