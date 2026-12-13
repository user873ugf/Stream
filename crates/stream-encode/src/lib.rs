//! Codificação de vídeo do Stream: H.264 feito pela placa de vídeo.
//!
//! [`codificador`] devolve um [`ConsumidorGpu`] para ligar na captura: cada quadro chega como
//! textura na GPU, é convertido para NV12 e redimensionado na própria GPU e vai para o encoder
//! de hardware da placa (NVENC na NVIDIA, AMF na AMD, Quick Sync na Intel). Os pacotes H.264
//! saem no [`Destino`]; o [`Painel`] mostra o estado. [`GravadorMp4`] salva os pacotes num
//! arquivo .mp4, para conferir a imagem codificada.
//!
//! Nesta fase só o Windows tem implementação (Media Foundation).

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use stream_capture::ConsumidorGpu;

#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
#[cfg(windows)]
use win as sistema;

#[cfg(not(windows))]
mod outros;
#[cfg(not(windows))]
use outros as sistema;

/// Resolução máxima do vídeo enviado. A imagem é reduzida para caber, mantendo a proporção.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolucao {
    P720,
    P1080,
    P1440,
    /// 4K: 3840 × 2160.
    P2160,
    /// Do tamanho da fonte (até 4K).
    Original,
}

impl Resolucao {
    pub const TODAS: [Resolucao; 5] = [
        Resolucao::P720,
        Resolucao::P1080,
        Resolucao::P1440,
        Resolucao::P2160,
        Resolucao::Original,
    ];

    pub fn nome(self) -> &'static str {
        match self {
            Resolucao::P720 => "720p",
            Resolucao::P1080 => "1080p",
            Resolucao::P1440 => "1440p",
            Resolucao::P2160 => "4K (2160p)",
            Resolucao::Original => "Original",
        }
    }

    /// Caixa (largura, altura) em que o vídeo tem que caber.
    pub fn caixa(self) -> (u32, u32) {
        match self {
            Resolucao::P720 => (1280, 720),
            Resolucao::P1080 => (1920, 1080),
            Resolucao::P1440 => (2560, 1440),
            Resolucao::P2160 => (3840, 2160),
            Resolucao::Original => (3840, 2160),
        }
    }
}

/// Configuração do encoder.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub resolucao: Resolucao,
    pub quadros_por_segundo: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            resolucao: Resolucao::P1080,
            quadros_por_segundo: 60,
        }
    }
}

/// Um pedaço do vídeo codificado: um quadro H.264 em formato Annex B (com códigos de início).
#[derive(Clone)]
pub struct Pacote {
    pub dados: Vec<u8>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Pacote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pacote")
            .field("bytes", &self.dados.len())
            .field("tempo_100ns", &self.tempo_100ns)
            .field("chave", &self.chave)
            .finish()
    }
}

/// Recebe cada pacote assim que sai do encoder (numa thread do encoder).
pub type Destino = Box<dyn FnMut(&Pacote) + Send>;

/// Situação do encoder, para mostrar na tela.
#[derive(Debug, Clone, Default)]
pub struct Estado {
    /// Nome do encoder da placa, ex.: "NVIDIA H.264 Encoder MFT".
    pub encoder: Option<String>,
    pub largura: u32,
    pub altura: u32,
    pub quadros_por_segundo: u32,
    /// Taxa de bits pedida ao encoder.
    pub bitrate_alvo: u32,
    /// Totais desde o início.
    pub quadros: u64,
    pub quadros_chave: u64,
    pub bytes: u64,
    /// Quadros descartados porque o encoder ainda estava ocupado.
    pub descartados: u64,
    /// Se a codificação parou ou nem começou.
    pub erro: Option<String>,
}

/// Leitura do [`Estado`] por outra thread, e pedidos ao encoder.
#[derive(Clone, Default)]
pub struct Painel(Arc<PainelInterno>);

#[derive(Default)]
struct PainelInterno {
    estado: Mutex<Estado>,
    pedido_chave: AtomicBool,
}

impl Painel {
    pub fn estado(&self) -> Estado {
        self.0
            .estado
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Pede que o próximo quadro seja um quadro-chave (alguém começou a assistir ou perdeu
    /// pacotes e precisa de uma imagem completa).
    pub fn pedir_quadro_chave(&self) {
        self.0.pedido_chave.store(true, Ordering::Relaxed);
    }

    /// `true` uma vez depois de um pedido de quadro-chave.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn quadro_chave_pedido(&self) -> bool {
        self.0.pedido_chave.swap(false, Ordering::Relaxed)
    }

    fn alterar(&self, f: impl FnOnce(&mut Estado)) {
        f(&mut self.0.estado.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// Cria o encoder. Ele só abre de fato no primeiro quadro (quando sabe o tamanho da imagem e
/// qual placa de vídeo a captura usa); se a placa não tiver encoder, o erro aparece no painel.
pub fn codificador(config: Config, destino: Destino) -> (Box<dyn ConsumidorGpu>, Painel) {
    let painel = Painel::default();
    let consumidor = sistema::Codificador::novo(config, destino, painel.clone());
    (Box::new(consumidor), painel)
}

/// Erro ao gravar o arquivo de teste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroGravacao(pub String);

impl fmt::Display for ErroGravacao {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ErroGravacao {}

/// Grava pacotes H.264 num arquivo .mp4 (sem codificar de novo). Começa no primeiro
/// quadro-chave que receber.
pub struct GravadorMp4 {
    interno: sistema::GravadorSistema,
}

impl GravadorMp4 {
    pub fn novo(
        caminho: &std::path::Path,
        largura: u32,
        altura: u32,
        quadros_por_segundo: u32,
    ) -> Result<Self, ErroGravacao> {
        Ok(Self {
            interno: sistema::GravadorSistema::novo(caminho, largura, altura, quadros_por_segundo)?,
        })
    }

    pub fn escrever(&mut self, pacote: &Pacote) -> Result<(), ErroGravacao> {
        self.interno.escrever(pacote)
    }

    /// Segundos de vídeo já gravados.
    pub fn segundos(&self) -> f64 {
        self.interno.segundos()
    }

    /// Fecha o arquivo. Sem isso o .mp4 fica ilegível.
    pub fn finalizar(self) -> Result<(), ErroGravacao> {
        self.interno.finalizar()
    }
}

/// Taxa de bits pedida ao encoder: cerca de 0,07 bit por pixel por quadro (boa para tela,
/// com texto nítido), entre 2 e 40 Mb/s.
pub fn bitrate_para(largura: u32, altura: u32, quadros_por_segundo: u32) -> u32 {
    let bits = u64::from(largura) * u64::from(altura) * u64::from(quadros_por_segundo) * 7 / 100;
    bits.clamp(2_000_000, 40_000_000) as u32
}

/// Tamanho do vídeo codificado: a fonte reduzida para caber na caixa, mantendo a proporção,
/// com largura e altura pares (exigência do NV12) e no mínimo 64 × 64.
pub fn tamanho_de_envio(largura: u32, altura: u32, caixa: (u32, u32)) -> (u32, u32) {
    let (l, a) = (largura.max(1) as f64, altura.max(1) as f64);
    let escala = (caixa.0 as f64 / l).min(caixa.1 as f64 / a).min(1.0);
    let par = |v: f64| ((v.round() as u32) & !1).max(64);
    (par(l * escala), par(a * escala))
}

/// Separa as unidades NAL de um trecho Annex B (sem os códigos de início).
pub fn unidades_nal(dados: &[u8]) -> Vec<&[u8]> {
    let mut inicios = Vec::new();
    let mut i = 0;
    while i + 3 <= dados.len() {
        if dados[i] == 0 && dados[i + 1] == 0 && dados[i + 2] == 1 {
            inicios.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    inicios
        .iter()
        .enumerate()
        .map(|(n, &ini)| {
            let mut fim = inicios.get(n + 1).map_or(dados.len(), |&prox| prox - 3);
            // Um código de 4 bytes (00 00 00 01) deixa um zero sobrando no fim da anterior.
            while fim > ini && dados[fim - 1] == 0 && inicios.get(n + 1).is_some() {
                fim -= 1;
            }
            &dados[ini..fim]
        })
        .filter(|nal| !nal.is_empty())
        .collect()
}

/// SPS e PPS (tipos 7 e 8) de um quadro-chave, em Annex B: o "cabeçalho" que o .mp4 precisa.
pub fn cabecalho_h264(quadro_chave: &[u8]) -> Option<Vec<u8>> {
    let mut cabecalho = Vec::new();
    let mut tem_sps = false;
    let mut tem_pps = false;
    for nal in unidades_nal(quadro_chave) {
        match nal[0] & 0x1F {
            7 => tem_sps = true,
            8 => tem_pps = true,
            _ => continue,
        }
        cabecalho.extend_from_slice(&[0, 0, 0, 1]);
        cabecalho.extend_from_slice(nal);
    }
    (tem_sps && tem_pps).then_some(cabecalho)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tamanho_cabe_na_caixa_e_e_par() {
        assert_eq!(tamanho_de_envio(3840, 2160, (1920, 1080)), (1920, 1080));
        assert_eq!(tamanho_de_envio(1457, 1709, (1920, 1080)), (920, 1080));
        // Menor que a caixa: fica do tamanho da fonte, arredondado para par.
        assert_eq!(tamanho_de_envio(801, 601, (1920, 1080)), (800, 600));
        assert_eq!(tamanho_de_envio(10, 10, (1920, 1080)), (64, 64));
    }

    #[test]
    fn envio_em_4k_nunca_aumenta_a_fonte() {
        let caixa = Resolucao::P2160.caixa();
        assert_eq!(tamanho_de_envio(3840, 2160, caixa), (3840, 2160));
        assert_eq!(tamanho_de_envio(2560, 1440, caixa), (2560, 1440));
        // Ultrawide: limitado pela largura.
        assert_eq!(tamanho_de_envio(5120, 1440, caixa), (3840, 1080));
        // Uns 35 Mb/s a 60 quadros/s.
        assert_eq!(bitrate_para(3840, 2160, 60), 34_836_480);
    }

    #[test]
    fn bitrate_tem_limites() {
        assert_eq!(bitrate_para(1920, 1080, 60), 8_709_120);
        assert_eq!(bitrate_para(320, 240, 30), 2_000_000);
        assert_eq!(bitrate_para(7680, 4320, 60), 40_000_000);
    }

    #[test]
    fn separa_nal_com_codigos_de_3_e_4_bytes() {
        let dados = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9,
        ];
        let nais = unidades_nal(&dados);
        assert_eq!(
            nais,
            vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]
        );
    }

    #[test]
    fn cabecalho_pega_sps_e_pps() {
        let dados = [
            0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3,
        ];
        assert_eq!(
            cabecalho_h264(&dados),
            Some(vec![0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2])
        );
        assert_eq!(cabecalho_h264(&[0, 0, 1, 0x41, 7]), None);
    }
}
