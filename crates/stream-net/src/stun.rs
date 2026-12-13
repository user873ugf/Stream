//! STUN (RFC 5389): pergunta a um servidor público "de que endereço você me vê?".
//!
//! Em casa, o PC tem um IP da rede local (192.168.x.x) e o roteador troca esse endereço pelo
//! IP público da internet (NAT). O endereço que o servidor STUN vê vira um candidato a mais
//! ("server reflexive") na negociação, e assim dois PCs em casas diferentes conseguem abrir o
//! caminho direto um para o outro. O servidor STUN só vê o seu IP público, nada da conversa.
//!
//! Não funciona em NAT simétrico (algumas redes de celular e de empresas), em que cada destino
//! recebe uma porta diferente: aí só um relay TURN resolveria, e este app não usa relay.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use crate::encontro::cripto::aleatorio;

/// Servidores STUN públicos e gratuitos.
pub const SERVIDORES: &[&str] = &[
    "stun.l.google.com:19302",
    "stun.cloudflare.com:3478",
    "stun1.l.google.com:19302",
];

const COOKIE: u32 = 0x2112_A442;

/// Quanto esperar as respostas.
const PRAZO: Duration = Duration::from_millis(900);

fn pedido(transacao: &[u8; 12]) -> [u8; 20] {
    let mut p = [0u8; 20];
    p[0..2].copy_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    p[4..8].copy_from_slice(&COOKIE.to_be_bytes());
    p[8..20].copy_from_slice(transacao);
    p
}

/// Lê o endereço de uma resposta de sucesso, se for desta transação.
fn ler_resposta(dados: &[u8], transacao: &[u8; 12]) -> Option<SocketAddr> {
    if dados.len() < 20
        || dados[0..2] != 0x0101u16.to_be_bytes()
        || dados[4..8] != COOKIE.to_be_bytes()
        || &dados[8..20] != transacao
    {
        return None;
    }
    let tamanho = usize::from(u16::from_be_bytes([dados[2], dados[3]]));
    let atributos = dados.get(20..20 + tamanho)?;
    let mut i = 0;
    let mut mapeado = None;
    while i + 4 <= atributos.len() {
        let tipo = u16::from_be_bytes([atributos[i], atributos[i + 1]]);
        let len = usize::from(u16::from_be_bytes([atributos[i + 2], atributos[i + 3]]));
        let valor = atributos.get(i + 4..i + 4 + len)?;
        if valor.len() >= 8 && valor[1] == 0x01 {
            let porta = u16::from_be_bytes([valor[2], valor[3]]);
            let ip = u32::from_be_bytes([valor[4], valor[5], valor[6], valor[7]]);
            match tipo {
                // XOR-MAPPED-ADDRESS
                0x0020 => {
                    let porta = porta ^ (COOKIE >> 16) as u16;
                    let ip = Ipv4Addr::from(ip ^ COOKIE);
                    return Some(SocketAddr::V4(SocketAddrV4::new(ip, porta)));
                }
                // MAPPED-ADDRESS (servidores antigos)
                0x0001 => {
                    mapeado = Some(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), porta)));
                }
                _ => {}
            }
        }
        i += 4 + len.div_ceil(4) * 4;
    }
    mapeado
}

/// Endereços IPv4 dos servidores STUN.
pub fn resolver_servidores() -> Vec<SocketAddr> {
    SERVIDORES
        .iter()
        .filter_map(|s| s.to_socket_addrs().ok())
        .flat_map(|e| e.filter(SocketAddr::is_ipv4).take(1))
        .collect()
}

/// Endereço público do socket visto de fora, se algum servidor responder a tempo. Usa o
/// prazo de leitura do próprio socket (curto) para não travar.
pub fn endereco_publico(socket: &UdpSocket, servidores: &[SocketAddr]) -> Option<SocketAddr> {
    if servidores.is_empty() {
        return None;
    }
    let transacao: [u8; 12] = aleatorio();
    let pedido = pedido(&transacao);
    for servidor in servidores {
        let _ = socket.send_to(&pedido, servidor);
    }
    let fim = Instant::now() + PRAZO;
    let mut buffer = [0u8; 576];
    while Instant::now() < fim {
        if let Ok((n, origem)) = socket.recv_from(&mut buffer)
            && servidores.contains(&origem)
            && let Some(endereco) = ler_resposta(&buffer[..n], &transacao)
        {
            return match endereco.ip() {
                IpAddr::V4(ip) if !ip.is_unspecified() => Some(endereco),
                _ => None,
            };
        }
    }
    None
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_xor_mapped_address() {
        let transacao = [5u8; 12];
        let ip = Ipv4Addr::new(203, 0, 113, 7);
        let porta: u16 = 54321;
        let mut r = vec![0x01, 0x01, 0, 12];
        r.extend_from_slice(&COOKIE.to_be_bytes());
        r.extend_from_slice(&transacao);
        r.extend_from_slice(&[0x00, 0x20, 0, 8, 0, 0x01]);
        r.extend_from_slice(&(porta ^ 0x2112).to_be_bytes());
        r.extend_from_slice(&(u32::from(ip) ^ COOKIE).to_be_bytes());
        assert_eq!(
            ler_resposta(&r, &transacao),
            Some(SocketAddr::V4(SocketAddrV4::new(ip, porta)))
        );
        assert_eq!(ler_resposta(&r, &[6u8; 12]), None);
    }
}
