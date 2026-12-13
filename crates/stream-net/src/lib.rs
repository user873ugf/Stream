//! Rede do Stream: o vídeo vai direto de um PC para o outro (P2P), cifrado, sem servidor no meio.
//!
//! - [`Transmissao`] (quem transmite) sorteia um **código de convite** (`k7m2-q9xa-4rtz-p8wd`),
//!   entra na sala dele por um meio de encontro ([`Encontro`]: servidor ou relays Nostr) e mostra
//!   quem pediu para entrar (**sala de espera**). Só quem é aceito recebe o endereço de rede.
//! - [`Recepcao`] (quem assiste) entra na mesma sala com o convite e pede para entrar.
//!
//! O meio de encontro só repassa mensagens cifradas com a chave do convite e assinadas com a
//! **identidade** de cada pessoa ([`Identidade`], Ed25519). As descrições da sessão (SDP, com
//! os endereços e as impressões dos certificados DTLS) vão cifradas só para a outra ponta.
//! Depois, o vídeo e o som vão por WebRTC sobre UDP: ICE acha o caminho direto (com ajuda de STUN
//! público para atravessar o roteador), DTLS combina as chaves e SRTP cifra cada pacote. Cada
//! lado mostra um código de segurança de 6 dígitos tirado dos dois certificados DTLS.
//!
//! Sem relay TURN: em NAT simétrico (algumas redes 4G e de empresas) a conexão direta pode
//! não abrir.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Arc;

pub use stream_core::CodecDeVideo;

pub mod encontro;
mod recepcao;
mod sessao;
mod stun;
mod transmissao;

pub use encontro::cripto::Identidade;
pub use encontro::{Encontro, PORTA_DO_SERVIDOR, RELAYS_PADRAO, SERVIDOR_PADRAO, SituacaoEncontro};
pub use recepcao::{EstadoRecepcao, FaseRecepcao, QuadroRecebido, Recepcao, SomRecebido};
pub use transmissao::{Emissor, Espectador, PedidoDeEntrada, Transmissao};

/// O que os dois lados precisam para conectar.
#[derive(Debug, Clone)]
pub struct ConfigConexao {
    /// Por onde achar a outra ponta.
    pub encontro: Encontro,
    /// Identidade deste PC (assina tudo o que vai pela sala).
    pub identidade: Identidade,
    /// Nome mostrado para a outra ponta.
    pub nome: String,
    /// Perguntar o endereço público a servidores STUN (para conectar redes diferentes).
    pub usar_stun: bool,
    /// Codecs de vídeo que este PC consegue usar: quem transmite lista os que sabe
    /// **codificar**, quem assiste os que sabe **decodificar**. A sessão usa o melhor em comum
    /// (AV1, depois HEVC, depois H.264). Vazio vale como só H.264.
    pub codecs: Vec<CodecDeVideo>,
}

impl ConfigConexao {
    /// Os codecs desta ponta, do melhor para o pior (H.264 se a lista estiver vazia).
    fn codecs(&self) -> Vec<CodecDeVideo> {
        let codecs = CodecDeVideo::ordenar(&self.codecs);
        if codecs.is_empty() {
            vec![CodecDeVideo::H264]
        } else {
            codecs
        }
    }
}

/// Uma pessoa do outro lado: o nome que ela escolheu e a identidade (chave pública).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pessoa {
    pub nome: String,
    pub identidade: [u8; 32],
    /// Resumo da identidade para conferir a olho (`7f3k-q2m9`).
    pub resumo: String,
}

/// Quantas pessoas podem assistir ao mesmo tempo.
pub const MAX_ESPECTADORES: usize = 3;

/// Um quadro de vídeo para enviar: H.264 e HEVC em Annex B (com códigos de início), AV1 em
/// OBUs com tamanho (o formato "low overhead" que os encoders entregam).
#[derive(Clone)]
pub struct Quadro {
    /// Só as sessões que negociaram este codec recebem o quadro.
    pub codec: CodecDeVideo,
    pub dados: Arc<[u8]>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Quadro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Quadro")
            .field("codec", &self.codec)
            .field("bytes", &self.dados.len())
            .field("tempo_100ns", &self.tempo_100ns)
            .field("chave", &self.chave)
            .finish()
    }
}

/// Um pacote de som Opus (20 ms) para enviar.
///
/// `tempo_100ns` usa o mesmo relógio dos quadros de vídeo ([`Quadro::tempo_100ns`]: o contador
/// de alta precisão do Windows, em unidades de 100 ns). É isso que deixa quem assiste tocar o
/// som junto com a imagem.
#[derive(Debug, Clone)]
pub struct Som {
    pub dados: Arc<[u8]>,
    pub tempo_100ns: i64,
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
    fn codigo_de_seguranca_nao_depende_da_ordem() {
        let a = [1u8, 2, 3];
        let b = [9u8, 8, 7];
        let c = codigo_de_seguranca(&a, &b);
        assert_eq!(c, codigo_de_seguranca(&b, &a));
        assert_eq!(c.len(), 7);
        assert_ne!(c, codigo_de_seguranca(&a, &[9, 8, 6]));
    }
}
