//! Rede do Stream: o vídeo vai direto de um PC para o outro (P2P), cifrado, sem servidor no meio.
//!
//! - [`Transmissao`] (quem transmite) sorteia um **código de convite** (32 letras, com o resumo da identidade dela),
//!   entra na sala dele por um meio de encontro ([`Encontro`]: servidor ou relays Nostr) e mostra
//!   quem pediu para entrar (**sala de espera**). Só quem é aceito recebe o endereço de rede.
//! - [`Recepcao`] (quem assiste) entra na mesma sala com o convite e pede para entrar.
//!
//! O meio de encontro só repassa mensagens cifradas com a chave do convite e assinadas com a
//! **identidade** de cada pessoa ([`Identidade`], Ed25519). As descrições da sessão (SDP, com
//! os endereços e as impressões dos certificados DTLS) vão cifradas só para a outra ponta.
//! Depois, o vídeo e o som vão por WebRTC sobre UDP: ICE acha o caminho direto (com ajuda de STUN
//! público para atravessar o roteador), DTLS combina as chaves e SRTP cifra cada pacote. Cada
//! lado mostra um código de segurança tirado dos dois certificados DTLS e das duas identidades.
//!
//! Dentro da mesma conexão, um canal de dados leva os avisos ([`avisos`]): sinal de vida, quem
//! está assistindo, pausa, escolha de resolução e desenhos. Falhas têm código e causa
//! ([`erros`]).
//!
//! Sem relay TURN: em NAT simétrico (algumas redes 4G e de empresas) a conexão direta pode
//! não abrir.

use std::fmt;
use std::sync::Arc;

use sha2::{Digest, Sha256};
pub use stream_core::{CodecDeVideo, Resolucao};

pub mod avisos;
pub mod desenho;
pub mod encontro;
pub mod erros;
pub mod nomes;
mod placas;
mod porta;
pub mod qualidade;
mod recepcao;
mod sessao;
mod stun;
mod transmissao;

pub use avisos::{Acontecimento, Participante, SituacaoDaImagem};
pub use desenho::Permissao;
pub use encontro::cripto::Identidade;
pub use encontro::{Encontro, PORTA_DO_SERVIDOR, RELAYS_PADRAO, SERVIDOR_PADRAO, SituacaoEncontro};
pub use erros::{Causa, Diagnostico, ErroRede, Lado};
pub use nomes::{limpar_nome, mesmo_nome};
pub use qualidade::{Versao, VersaoEmUso};
pub use recepcao::{EstadoRecepcao, FaseRecepcao, QuadroRecebido, Recepcao, SomRecebido};
pub use transmissao::{Emissor, Espectador, FalhaDeEntrada, PedidoDeEntrada, Transmissao};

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
    /// Pedir ao roteador para abrir uma porta (UPnP, NAT-PMP, PCP) enquanto dura a conexão.
    pub abrir_porta: bool,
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
    /// Só as sessões que recebem esta versão (codec e resolução) ganham o quadro.
    pub versao: Versao,
    pub dados: Arc<[u8]>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Quadro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Quadro")
            .field("versao", &self.versao)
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

/// Código de segurança de 12 dígitos ("482 913 077 154"): um resumo SHA-256 das impressões
/// digitais DTLS e das identidades dos dois lados. A ordem não importa: os dois PCs calculam o
/// mesmo número.
pub fn codigo_de_seguranca(a: (&[u8], &[u8; 32]), b: (&[u8], &[u8; 32])) -> String {
    let resumo = |(impressao, identidade): (&[u8], &[u8; 32])| -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"stream-codigo-v2");
        hash.update((impressao.len() as u32).to_be_bytes());
        hash.update(impressao);
        hash.update(identidade);
        hash.finalize().into()
    };
    let (a, b) = (resumo(a), resumo(b));
    let (primeiro, segundo) = if a <= b { (a, b) } else { (b, a) };
    let hash = Sha256::digest([primeiro, segundo].concat());
    let numero = hash[..8].iter().fold(0u64, |n, b| (n << 8) | u64::from(*b)) % 1_000_000_000_000;
    let digitos = format!("{numero:012}");
    [&digitos[..3], &digitos[3..6], &digitos[6..9], &digitos[9..]].join(" ")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn codigo_de_seguranca_nao_depende_da_ordem_e_inclui_as_identidades() {
        let (ana, bia, eva) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let a: (&[u8], _) = (&[1, 2, 3], &ana);
        let b: (&[u8], _) = (&[9, 8, 7], &bia);
        let c = codigo_de_seguranca(a, b);
        assert_eq!(c, codigo_de_seguranca(b, a));
        assert_eq!(c.len(), 15);
        assert_ne!(c, codigo_de_seguranca(a, (&[9, 8, 6], &bia)));
        assert_ne!(c, codigo_de_seguranca(a, (&[9, 8, 7], &eva)));
    }
}
