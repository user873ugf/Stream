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
//! Cada pessoa assistindo pode precisar de uma [`Versao`] diferente (o melhor codec que o PC
//! dela decodifica, na resolução que ela escolheu). [`codificadores`] liga vários encoders na
//! mesma captura, um por versão pedida em [`Grupo::definir_versoes`]. A taxa de bits muda com o
//! encoder aberto ([`Painel::definir_bitrate`]). [`codecs_suportados`] diz quais codecs este PC
//! codifica.

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub use stream_capture::ConsumidorGpu;
use stream_capture::QuadroGpu;
pub use stream_core::{CodecDeVideo, Resolucao, Versao, VersaoEmUso, bitrate_para};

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

/// Configuração do encoder.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub codec: CodecDeVideo,
    pub resolucao: Resolucao,
    pub quadros_por_segundo: u32,
}

impl Config {
    pub fn versao(&self) -> Versao {
        Versao {
            codec: self.codec,
            resolucao: self.resolucao,
        }
    }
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
    pub versao: Versao,
    pub dados: Vec<u8>,
    /// Momento do quadro, em unidades de 100 ns.
    pub tempo_100ns: i64,
    /// Quadro-chave (decodificável sozinho).
    pub chave: bool,
}

impl fmt::Debug for Pacote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pacote")
            .field("versao", &self.versao)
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
    /// Taxa de bits máxima pedida (0 = a ideal para o tamanho).
    bitrate: AtomicU32,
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

    /// Limita a taxa de bits, também com o encoder já aberto. O encoder nunca passa da taxa
    /// ideal para o tamanho da imagem.
    pub fn definir_bitrate(&self, bitrate: u32) {
        self.0.bitrate.store(bitrate, Ordering::Relaxed);
    }

    /// A taxa que o encoder deve usar, dada a ideal para o tamanho.
    fn bitrate(&self, ideal: u32) -> u32 {
        match self.0.bitrate.load(Ordering::Relaxed) {
            0 => ideal,
            pedida => pedida.min(ideal),
        }
    }

    /// A taxa nova, se mudou o bastante para valer a pena mexer no encoder.
    #[allow(dead_code)]
    fn bitrate_novo(&self, atual: u32, ideal: u32) -> Option<u32> {
        let nova = self.bitrate(ideal);
        let mudou = nova.abs_diff(atual) > atual / 20 || (nova == ideal && atual != ideal);
        mudou.then_some(nova)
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

/// Vários encoders ligados na mesma captura, um por versão (codec e resolução). Feito para quem
/// transmite para várias pessoas: quem tem um PC que só decodifica H.264 recebe H.264, quem
/// decodifica HEVC recebe HEVC, quem escolheu 720p recebe 720p, cada um do seu encoder.
/// Clonável; a captura fica com o outro lado.
#[derive(Clone, Default)]
pub struct Grupo(Arc<Mutex<Vec<Pedido>>>);

/// Uma versão que deve ter encoder.
#[derive(Clone)]
struct Pedido {
    versao: Versao,
    quadros_por_segundo: u32,
    painel: Painel,
}

impl Grupo {
    /// Quais versões devem ter encoder. As novas abrem no próximo quadro (começando num
    /// quadro-chave); as que saíram da lista fecham; nas que ficam, a taxa de bits e os quadros
    /// por segundo mudam sem reabrir.
    pub fn definir_versoes(&self, versoes: &[VersaoEmUso]) {
        let mut pedidos = travar(&self.0);
        pedidos.retain(|p| versoes.iter().any(|v| v.versao == p.versao));
        for v in versoes {
            let i = match pedidos.iter().position(|p| p.versao == v.versao) {
                Some(i) => i,
                None => {
                    let painel = Painel::default();
                    painel.alterar(|e| e.codec = Some(v.versao.codec));
                    pedidos.push(Pedido {
                        versao: v.versao,
                        quadros_por_segundo: v.quadros_por_segundo,
                        painel,
                    });
                    pedidos.len() - 1
                }
            };
            pedidos[i].quadros_por_segundo = v.quadros_por_segundo;
            pedidos[i].painel.definir_bitrate(v.bitrate);
        }
        pedidos.sort_by_key(|p| p.versao);
    }

    /// Painel de cada encoder, do melhor codec para o pior.
    pub fn paineis(&self) -> Vec<(Versao, Painel)> {
        travar(&self.0)
            .iter()
            .map(|p| (p.versao, p.painel.clone()))
            .collect()
    }

    /// Pede um quadro-chave a todos os encoders.
    pub fn pedir_quadro_chave(&self) {
        for p in travar(&self.0).iter() {
            p.painel.pedir_quadro_chave();
        }
    }
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cria o lado da captura de um [`Grupo`]. Começa com as versões que já estiverem no grupo.
pub fn codificadores(grupo: Grupo, destino: DestinoCompartilhado) -> Box<dyn ConsumidorGpu> {
    Box::new(Multiplos {
        grupo,
        destino,
        abertos: Vec::new(),
    })
}

/// Um encoder aberto do grupo.
struct Aberto {
    versao: Versao,
    painel: Painel,
    ritmo: Ritmo,
    encoder: Box<dyn ConsumidorGpu>,
}

/// Deixa passar no máximo tantos quadros por segundo, sem reabrir o encoder.
#[derive(Default)]
struct Ritmo {
    quadros_por_segundo: u32,
    /// Quando o próximo quadro pode passar.
    proximo: i64,
}

impl Ritmo {
    fn passa(&mut self, tempo_100ns: i64) -> bool {
        let intervalo = 10_000_000 / i64::from(self.quadros_por_segundo.max(1));
        // Um quarto de folga: a captura não entrega os quadros exatamente no horário.
        if tempo_100ns < self.proximo - intervalo / 4 {
            return false;
        }
        // Segue a grade para não perder ritmo; depois de uma parada, recomeça daqui.
        self.proximo = (self.proximo + intervalo).max(tempo_100ns + intervalo / 2);
        true
    }
}

struct Multiplos {
    grupo: Grupo,
    destino: DestinoCompartilhado,
    abertos: Vec<Aberto>,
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
            let aberto = &mut self.abertos[i];
            match pedidos
                .iter()
                .find(|p| Arc::ptr_eq(&p.painel.0, &aberto.painel.0))
            {
                Some(p) => {
                    aberto.ritmo.quadros_por_segundo = p.quadros_por_segundo;
                    i += 1;
                }
                None => fechar.push(self.abertos.remove(i)),
            }
        }
        for p in pedidos.iter() {
            if self.abertos.iter().any(|a| a.versao == p.versao) {
                continue;
            }
            let config = Config {
                codec: p.versao.codec,
                resolucao: p.versao.resolucao,
                quadros_por_segundo: p.quadros_por_segundo,
            };
            let destino = Arc::clone(&self.destino);
            let encoder =
                sistema::Codificador::novo(config, Box::new(move |q| destino(q)), p.painel.clone());
            self.abertos.push(Aberto {
                versao: p.versao,
                painel: p.painel.clone(),
                ritmo: Ritmo {
                    quadros_por_segundo: p.quadros_por_segundo,
                    proximo: 0,
                },
                encoder: Box::new(encoder),
            });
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
        for aberto in &mut self.abertos {
            if aberto.ritmo.passa(quadro.tempo_100ns) {
                aberto.encoder.quadro(quadro);
            }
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
        if pacote.versao.codec != CodecDeVideo::H264 {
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
    fn ritmo_corta_60_para_30_e_deixa_passar_o_que_ja_e_lento() {
        let contar = |fps, intervalo: i64, quadros: i64| {
            let mut ritmo = Ritmo {
                quadros_por_segundo: fps,
                proximo: 0,
            };
            (0..quadros)
                .filter(|i| ritmo.passa(1_000_000_000 + i * intervalo))
                .count()
        };
        assert_eq!(contar(60, 166_667, 600), 600);
        let metade = contar(30, 166_667, 600);
        assert!((295..=305).contains(&metade), "{metade}");
        // Uma tela a 144 Hz cortada para 60.
        let de_144 = contar(60, 69_444, 1440);
        assert!((570..=610).contains(&de_144), "{de_144}");
        assert_eq!(contar(60, 5_000_000, 20), 20);
    }

    #[test]
    fn taxa_so_muda_quando_vale_a_pena() {
        let painel = Painel::default();
        assert_eq!(painel.bitrate(8_000_000), 8_000_000);
        painel.definir_bitrate(20_000_000);
        assert_eq!(painel.bitrate(8_000_000), 8_000_000, "nunca acima da ideal");
        painel.definir_bitrate(7_900_000);
        assert_eq!(painel.bitrate_novo(8_000_000, 8_000_000), None);
        painel.definir_bitrate(4_000_000);
        assert_eq!(painel.bitrate_novo(8_000_000, 8_000_000), Some(4_000_000));
        painel.definir_bitrate(0);
        assert_eq!(painel.bitrate_novo(7_900_000, 8_000_000), Some(8_000_000));
    }

    #[test]
    fn grupo_mantem_o_encoder_que_continua() {
        let v = |resolucao, bitrate| VersaoEmUso {
            versao: Versao {
                codec: CodecDeVideo::H264,
                resolucao,
            },
            bitrate,
            quadros_por_segundo: 60,
        };
        let grupo = Grupo::default();
        grupo.definir_versoes(&[v(Resolucao::P1080, 8_000_000)]);
        let antes = grupo.paineis()[0].1.clone();
        grupo.definir_versoes(&[
            v(Resolucao::P720, 3_000_000),
            v(Resolucao::P1080, 5_000_000),
        ]);
        let paineis = grupo.paineis();
        assert_eq!(paineis.len(), 2);
        let (_, depois) = paineis
            .iter()
            .find(|(v, _)| v.resolucao == Resolucao::P1080)
            .unwrap();
        assert!(Arc::ptr_eq(&antes.0, &depois.0));
        assert_eq!(depois.bitrate(8_000_000), 5_000_000);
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
