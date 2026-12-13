//! Codificação de vídeo do Stream: H.264, HEVC ou AV1 feito pela placa de vídeo.
//!
//! [`codificador`] devolve um [`ConsumidorGpu`] para ligar na captura: cada quadro chega como
//! textura na GPU, é convertido para NV12 e redimensionado na própria GPU e vai para o encoder
//! de hardware da placa (NVENC na NVIDIA, AMF na AMD, Quick Sync na Intel). Os pacotes saem no
//! [`Destino`]; o [`Painel`] mostra o estado. [`GravadorMp4`] salva os pacotes H.264 num
//! arquivo .mp4, para conferir a imagem codificada.
//!
//! Por sistema: Media Foundation no Windows; GStreamer no Linux (VA-API, NVENC, e x264 como
//! reserva para o H.264); VideoToolbox no macOS (H.264 e HEVC; a Apple não codifica AV1).
//!
//! Cada pessoa assistindo pode precisar de um codec diferente (o melhor que o PC dela
//! decodifica). [`codificadores`] liga vários encoders na mesma captura, um por codec pedido em
//! [`Grupo::definir_codecs`]. [`codecs_suportados`] diz quais codecs este PC codifica.

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use stream_capture::ConsumidorGpu;
use stream_capture::QuadroGpu;
pub use stream_core::CodecDeVideo;

#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
#[cfg(windows)]
use win as sistema;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sistema;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac;
#[cfg(target_os = "macos")]
use mac as sistema;

#[cfg(any(target_os = "macos", test))]
mod gravador_mp4;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod outros;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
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
    pub codec: CodecDeVideo,
    pub resolucao: Resolucao,
    pub quadros_por_segundo: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            codec: CodecDeVideo::H264,
            resolucao: Resolucao::P1080,
            quadros_por_segundo: 60,
        }
    }
}

/// Um pedaço do vídeo codificado: um quadro inteiro. H.264 e HEVC em Annex B (com códigos de
/// início); AV1 em OBUs com tamanho ("low overhead bitstream format").
#[derive(Clone)]
pub struct Pacote {
    pub codec: CodecDeVideo,
    pub dados: Vec<u8>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Pacote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pacote")
            .field("codec", &self.codec)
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
    /// Codec que este encoder produz.
    pub codec: Option<CodecDeVideo>,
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
    #[allow(dead_code)]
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
    painel.alterar(|e| e.codec = Some(config.codec));
    let consumidor = sistema::Codificador::novo(config, destino, painel.clone());
    (Box::new(consumidor), painel)
}

/// Codecs que este PC sabe codificar, do melhor para o pior. A primeira chamada consulta o
/// sistema (pode demorar um pouco); as outras devolvem a mesma lista.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    static CODECS: std::sync::OnceLock<Vec<CodecDeVideo>> = std::sync::OnceLock::new();
    CODECS
        .get_or_init(|| CodecDeVideo::ordenar(&sistema::codecs_suportados()))
        .clone()
}

/// Recebe os pacotes de todos os encoders de um [`Grupo`] (em threads de encoder diferentes).
pub type DestinoCompartilhado = Arc<dyn Fn(&Pacote) + Send + Sync>;

/// Vários encoders ligados na mesma captura, um por codec. Feito para quem transmite para
/// várias pessoas: quem tem um PC que só decodifica H.264 recebe H.264, quem decodifica HEVC
/// recebe HEVC, cada um do seu encoder. Clonável; a captura fica com o outro lado.
#[derive(Clone, Default)]
pub struct Grupo(Arc<Mutex<Pedidos>>);

#[derive(Default)]
struct Pedidos {
    /// Codecs que devem ter encoder.
    codecs: Vec<CodecDeVideo>,
    /// Painel de cada encoder aberto (ou prestes a abrir).
    paineis: Vec<(CodecDeVideo, Painel)>,
}

impl Grupo {
    /// Quais codecs devem ter encoder. Os novos abrem no próximo quadro (começando num
    /// quadro-chave); os que saíram da lista fecham.
    pub fn definir_codecs(&self, codecs: &[CodecDeVideo]) {
        let codecs = CodecDeVideo::ordenar(codecs);
        let mut pedidos = travar(&self.0);
        if pedidos.codecs != codecs {
            pedidos.paineis.retain(|(c, _)| codecs.contains(c));
            for &codec in &codecs {
                if !pedidos.paineis.iter().any(|(c, _)| *c == codec) {
                    let painel = Painel::default();
                    painel.alterar(|e| e.codec = Some(codec));
                    pedidos.paineis.push((codec, painel));
                }
            }
            pedidos.codecs = codecs;
        }
    }

    /// Os codecs pedidos agora, do melhor para o pior.
    pub fn codecs(&self) -> Vec<CodecDeVideo> {
        travar(&self.0).codecs.clone()
    }

    /// Painel de cada encoder, do melhor codec para o pior.
    pub fn paineis(&self) -> Vec<(CodecDeVideo, Painel)> {
        let pedidos = travar(&self.0);
        pedidos
            .codecs
            .iter()
            .filter_map(|c| pedidos.paineis.iter().find(|(p, _)| p == c).cloned())
            .collect()
    }

    /// Pede um quadro-chave a todos os encoders.
    pub fn pedir_quadro_chave(&self) {
        for (_, painel) in &travar(&self.0).paineis {
            painel.pedir_quadro_chave();
        }
    }
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cria o lado da captura de um [`Grupo`]. `config.codec` é ignorado: cada encoder usa o codec
/// pedido. Começa com os codecs que já estiverem no grupo.
pub fn codificadores(
    config: Config,
    grupo: Grupo,
    destino: DestinoCompartilhado,
) -> Box<dyn ConsumidorGpu> {
    Box::new(Multiplos {
        config,
        grupo,
        destino,
        abertos: Vec::new(),
    })
}

struct Multiplos {
    config: Config,
    grupo: Grupo,
    destino: DestinoCompartilhado,
    abertos: Vec<(CodecDeVideo, Painel, Box<dyn ConsumidorGpu>)>,
}

impl Multiplos {
    /// Abre e fecha encoders para ficar igual ao pedido. Se o pedido estiver sendo mudado
    /// agora mesmo, fica como está até o próximo quadro (a thread do quadro nunca espera).
    fn sincronizar(&mut self) {
        let Ok(pedidos) = self.grupo.0.try_lock() else {
            return;
        };
        // Os que saíram fecham depois de soltar o pedido, numa thread à parte (ver abaixo).
        let mut fechar = Vec::new();
        let mut i = 0;
        while i < self.abertos.len() {
            let (codec, painel, _) = &self.abertos[i];
            if pedidos
                .paineis
                .iter()
                .any(|(c, p)| c == codec && Arc::ptr_eq(&p.0, &painel.0))
            {
                i += 1;
            } else {
                fechar.push(self.abertos.remove(i));
            }
        }
        for (codec, painel) in &pedidos.paineis {
            if self.abertos.iter().any(|(c, _, _)| c == codec) {
                continue;
            }
            let config = Config {
                codec: *codec,
                ..self.config
            };
            let destino = Arc::clone(&self.destino);
            let consumidor =
                sistema::Codificador::novo(config, Box::new(move |p| destino(p)), painel.clone());
            self.abertos
                .push((*codec, painel.clone(), Box::new(consumidor)));
        }
        drop(pedidos);
        if !fechar.is_empty() {
            // Fechar um encoder espera a thread dele terminar, e no Windows ela pode precisar da
            // placa de vídeo que a captura segura durante o aviso de quadro: esperar aqui
            // travava o app inteiro (quem assiste entrava, o codec mudava e o encoder antigo
            // fechava). Fecha numa thread à parte; a captura segue sem esperar.
            let _ = std::thread::Builder::new()
                .name("fechar-encoder".into())
                .spawn(move || drop(fechar));
        }
    }
}

impl ConsumidorGpu for Multiplos {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>) {
        self.sincronizar();
        for (_, _, encoder) in &mut self.abertos {
            encoder.quadro(quadro);
        }
    }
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

    /// Grava um pacote. Pacotes que não são H.264 são ignorados.
    pub fn escrever(&mut self, pacote: &Pacote) -> Result<(), ErroGravacao> {
        if pacote.codec != CodecDeVideo::H264 {
            return Ok(());
        }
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
