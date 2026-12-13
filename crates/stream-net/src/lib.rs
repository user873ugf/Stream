//! Rede do Stream: o vídeo vai direto de um PC para o outro (P2P), cifrado, sem servidor no meio.
//!
//! - [`Transmissao`] (quem transmite) espera conexões numa porta TCP. Quem quiser assistir usa o
//!   código da transmissão, `IP:porta` (ex.: `192.168.0.10:47800`, ou `127.0.0.1:47800` no mesmo PC).
//! - [`Recepcao`] (quem assiste) conecta nesse endereço.
//!
//! A conexão TCP só troca as descrições da sessão (SDP) e avisa quando alguém sai. O vídeo vai
//! por WebRTC sobre UDP: ICE escolhe o caminho direto entre os dois PCs, DTLS combina as chaves
//! e SRTP cifra cada pacote de vídeo. Cada lado mostra um código de segurança de 6 dígitos,
//! tirado das impressões digitais dos certificados DTLS dos dois: se for igual nos dois PCs,
//! ninguém se meteu no meio.
//!
//! Esta fase não usa STUN nem TURN: funciona no mesmo PC e na mesma rede local. Convite por link,
//! sala de espera e identidade (que assina a troca de SDP) chegam na fase 4.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

mod recepcao;
mod sessao;
mod sinalizacao;
mod transmissao;

pub use recepcao::{EstadoRecepcao, FaseRecepcao, QuadroRecebido, Recepcao};
pub use transmissao::{Emissor, Espectador, Transmissao};

/// Porta TCP padrão da transmissão (se estiver ocupada, usa uma das seguintes).
pub const PORTA_PADRAO: u16 = 47800;

/// Quantas pessoas podem assistir ao mesmo tempo.
pub const MAX_ESPECTADORES: usize = 3;

/// Um quadro H.264 (Annex B, com códigos de início) para enviar.
#[derive(Clone)]
pub struct Quadro {
    pub dados: Arc<[u8]>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Quadro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Quadro")
            .field("bytes", &self.dados.len())
            .field("tempo_100ns", &self.tempo_100ns)
            .field("chave", &self.chave)
            .finish()
    }
}

/// Erro de rede, já em texto para mostrar na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroRede(pub String);

impl fmt::Display for ErroRede {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroRede {}

impl From<std::io::Error> for ErroRede {
    fn from(e: std::io::Error) -> Self {
        ErroRede(e.to_string())
    }
}

/// Endereço IPv4 deste PC na rede local, se houver rede.
///
/// "Conectar" um socket UDP não envia nada: só pergunta ao sistema qual placa de rede seria
/// usada para sair, e assim descobre o IP dela.
pub fn ip_da_rede_local() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// IPs em que a sessão WebRTC escuta: o 127.0.0.1 (duas instâncias no mesmo PC) e o da rede
/// local (outro PC).
fn ips_locais() -> Vec<IpAddr> {
    let mut ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
    if let Some(ip) = ip_da_rede_local() {
        ips.push(IpAddr::V4(ip));
    }
    ips
}

/// Lê um código de transmissão: `IP:porta`, ou só `IP` (porta padrão).
pub fn ler_codigo(codigo: &str) -> Result<SocketAddr, ErroRede> {
    let codigo = codigo.trim();
    if codigo.is_empty() {
        return Err(ErroRede("digite o código da transmissão".into()));
    }
    if let Ok(endereco) = codigo.parse::<SocketAddr>() {
        return Ok(endereco);
    }
    if let Ok(ip) = codigo.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, PORTA_PADRAO));
    }
    Err(ErroRede(format!(
        "\"{codigo}\" não é um código válido (o formato é IP:porta, ex.: 127.0.0.1:{PORTA_PADRAO})"
    )))
}

/// Código de segurança de 6 dígitos ("482 913") tirado das impressões digitais DTLS dos dois
/// lados. A ordem não importa: os dois PCs calculam o mesmo número.
pub fn codigo_de_seguranca(a: &[u8], b: &[u8]) -> String {
    let (primeiro, segundo) = if a <= b { (a, b) } else { (b, a) };
    // FNV-1a de 64 bits: simples e igual em qualquer máquina. Não é ele que protege (quem
    // protege é o DTLS); só resume as duas impressões para conferir a olho.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in primeiro.iter().chain([0u8].iter()).chain(segundo) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let numero = hash % 1_000_000;
    format!("{:03} {:03}", numero / 1000, numero % 1000)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_codigos() {
        assert_eq!(
            ler_codigo(" 127.0.0.1:47801 ").unwrap(),
            "127.0.0.1:47801".parse().unwrap()
        );
        assert_eq!(
            ler_codigo("192.168.0.10").unwrap(),
            "192.168.0.10:47800".parse().unwrap()
        );
        assert!(ler_codigo("").is_err());
        assert!(ler_codigo("abc").is_err());
    }

    #[test]
    fn codigo_de_seguranca_nao_depende_da_ordem() {
        let a = [1u8, 2, 3];
        let b = [9u8, 8, 7];
        let c = codigo_de_seguranca(&a, &b);
        assert_eq!(c, codigo_de_seguranca(&b, &a));
        assert_eq!(c.len(), 7);
        assert_ne!(c, codigo_de_seguranca(&a, &[9, 8, 6]));
    }
}
