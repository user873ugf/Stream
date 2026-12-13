//! Decodificação de vídeo do Stream: transforma os quadros recebidos (H.264, HEVC ou AV1) em
//! imagens.
//!
//! [`Decodificador`] tem uma thread própria. Quem recebe o vídeo chama [`Decodificador::enviar`]
//! com o codec e cada quadro, na ordem em que chegou; a interface pega a imagem mais nova com
//! [`Decodificador::ultimo_quadro`]. No Windows os decodificadores do Media Foundation usam a
//! placa de vídeo (DXVA) quando ela oferece; senão decodificam no processador. No Linux, os
//! decodificadores do GStreamer (VA-API, NVDEC, FFmpeg, dav1d); no macOS, o VideoToolbox
//! (H.264 e HEVC). [`codecs_suportados`] diz quais codecs este PC decodifica (vai na negociação da conexão).
//!
//! A imagem decodificada (NV12) vira RGBA na CPU, pronta para virar textura na tela.

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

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

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod outros;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use outros as sistema;

/// Se a fila passar disso, o decodificador está atrasado: pula até o próximo quadro-chave.
const FILA_MAXIMA: usize = 30;

/// Uma imagem decodificada, em RGBA (4 bytes por pixel, linha após linha).
pub struct QuadroDecodificado {
    pub largura: u32,
    pub altura: u32,
    pub rgba: Vec<u8>,
}

/// Situação do decodificador, para mostrar na tela.
#[derive(Debug, Clone, Default)]
pub struct Estado {
    /// Codec do vídeo que está chegando.
    pub codec: Option<CodecDeVideo>,
    /// Nome do decodificador, ex.: "Microsoft H.264 (na placa de vídeo)".
    pub decodificador: Option<String>,
    /// Decodificando na placa de vídeo (DXVA).
    pub na_placa: bool,
    pub largura: u32,
    pub altura: u32,
    /// Imagens decodificadas desde o início.
    pub quadros: u64,
    /// Quadros que o decodificador recusou ou que foram pulados por atraso.
    pub falhas: u64,
    /// Se o decodificador não abriu ou parou.
    pub erro: Option<String>,
}

/// Decodificador com thread própria. Para ao ser descartado.
pub struct Decodificador {
    fila: Option<Sender<(CodecDeVideo, Arc<[u8]>)>>,
    compartilhado: Arc<Compartilhado>,
    thread: Option<JoinHandle<()>>,
}

struct Compartilhado {
    estado: Mutex<Estado>,
    ultimo: Mutex<Option<QuadroDecodificado>>,
    pendentes: AtomicUsize,
    precisa_chave: AtomicBool,
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Decodificador {
    /// Abre o decodificador. `ao_decodificar` é chamado (na thread dele) a cada imagem nova,
    /// para a interface se redesenhar.
    pub fn novo(ao_decodificar: Arc<dyn Fn() + Send + Sync>) -> Self {
        let compartilhado = Arc::new(Compartilhado {
            estado: Mutex::new(Estado::default()),
            ultimo: Mutex::new(None),
            pendentes: AtomicUsize::new(0),
            precisa_chave: AtomicBool::new(false),
        });
        let (fila, recebe) = mpsc::channel();
        let c = Arc::clone(&compartilhado);
        let thread = thread::Builder::new()
            .name("decodificador".into())
            .spawn(move || laco(recebe, &c, &*ao_decodificar))
            .ok();
        if thread.is_none() {
            travar(&compartilhado.estado).erro = Some("não deu para criar a thread".into());
        }
        Self {
            fila: Some(fila),
            compartilhado,
            thread,
        }
    }

    /// Entrega um quadro para decodificar (H.264 e HEVC em Annex B, AV1 em OBUs). Se o codec
    /// mudar, o decodificador é trocado. Não bloqueia.
    pub fn enviar(&self, codec: CodecDeVideo, dados: Arc<[u8]>) {
        if let Some(fila) = &self.fila
            && fila.send((codec, dados)).is_ok()
        {
            self.compartilhado.pendentes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A imagem mais nova desde a última chamada.
    pub fn ultimo_quadro(&self) -> Option<QuadroDecodificado> {
        travar(&self.compartilhado.ultimo).take()
    }

    pub fn estado(&self) -> Estado {
        travar(&self.compartilhado.estado).clone()
    }

    /// `true` uma vez depois que o decodificador perdeu o fio (quadro recusado ou pulado):
    /// quem recebe deve pedir um quadro-chave a quem transmite.
    pub fn precisa_quadro_chave(&self) -> bool {
        self.compartilhado
            .precisa_chave
            .swap(false, Ordering::Relaxed)
    }
}

impl Drop for Decodificador {
    fn drop(&mut self) {
        drop(self.fila.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Codecs que este PC sabe decodificar, do melhor para o pior. A primeira chamada consulta o
/// sistema (pode demorar um pouco); as outras devolvem a mesma lista.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    static CODECS: std::sync::OnceLock<Vec<CodecDeVideo>> = std::sync::OnceLock::new();
    CODECS
        .get_or_init(|| CodecDeVideo::ordenar(&sistema::codecs_suportados()))
        .clone()
}

fn laco(
    recebe: Receiver<(CodecDeVideo, Arc<[u8]>)>,
    c: &Compartilhado,
    ao_decodificar: &(dyn Fn() + Sync),
) {
    let mut motor: Option<(CodecDeVideo, sistema::Motor)> = None;
    // Só começa num quadro-chave: os outros dependem de imagens que não temos.
    let mut esperando_chave = true;
    let mut numero: i64 = 0;
    while let Ok((codec, dados)) = recebe.recv() {
        let pendentes = c
            .pendentes
            .fetch_sub(1, Ordering::Relaxed)
            .saturating_sub(1);
        if motor.as_ref().is_none_or(|(atual, _)| *atual != codec) {
            // Primeiro quadro, ou quem transmite trocou de codec: abre o decodificador certo.
            motor = None;
            esperando_chave = true;
            match sistema::Motor::abrir(codec) {
                Ok(m) => {
                    let mut estado = travar(&c.estado);
                    estado.codec = Some(codec);
                    estado.decodificador = Some(m.nome());
                    estado.na_placa = m.na_placa();
                    estado.erro = None;
                    motor = Some((codec, m));
                }
                Err(e) => {
                    let mut estado = travar(&c.estado);
                    estado.codec = Some(codec);
                    estado.falhas += 1;
                    estado.erro = Some(e);
                    continue;
                }
            }
        }
        let Some((_, motor)) = motor.as_mut() else {
            continue;
        };
        let chave = tem_quadro_chave(codec, &dados);
        if pendentes > FILA_MAXIMA && !esperando_chave {
            // Atrasou demais: joga fora até o próximo quadro-chave para voltar ao vivo.
            esperando_chave = true;
            c.precisa_chave.store(true, Ordering::Relaxed);
        }
        if esperando_chave {
            if !chave {
                travar(&c.estado).falhas += 1;
                continue;
            }
            esperando_chave = false;
        }
        numero += 1;
        let resultado = motor.decodificar(&dados, numero * 166_667, &mut |quadro| {
            {
                let mut estado = travar(&c.estado);
                estado.quadros += 1;
                estado.largura = quadro.largura;
                estado.altura = quadro.altura;
            }
            *travar(&c.ultimo) = Some(quadro);
            ao_decodificar();
        });
        if let Err(e) = resultado {
            let mut estado = travar(&c.estado);
            estado.falhas += 1;
            estado.erro = Some(e);
            esperando_chave = true;
            c.precisa_chave.store(true, Ordering::Relaxed);
        } else if travar(&c.estado).erro.is_some() {
            travar(&c.estado).erro = None;
        }
    }
}

/// O trecho tem um quadro decodificável sozinho? H.264: NAL IDR (tipo 5). HEVC: NAL IRAP
/// (tipos 16 a 21). AV1: traz o cabeçalho de sequência, que os encoders mandam junto de cada
/// quadro-chave.
pub fn tem_quadro_chave(codec: CodecDeVideo, dados: &[u8]) -> bool {
    match codec {
        CodecDeVideo::H264 => tem_nal(dados, |cabecalho| cabecalho & 0x1F == 5),
        CodecDeVideo::H265 => tem_nal(dados, |cabecalho| {
            (16..=21).contains(&((cabecalho >> 1) & 0x3F))
        }),
        CodecDeVideo::Av1 => tem_cabecalho_de_sequencia_av1(dados),
    }
}

/// Percorre as OBUs (cada uma com o campo de tamanho) procurando um cabeçalho de sequência.
fn tem_cabecalho_de_sequencia_av1(dados: &[u8]) -> bool {
    let mut i = 0;
    while i < dados.len() {
        let cabecalho = dados[i];
        let tipo = (cabecalho >> 3) & 0x0F;
        if tipo == 1 {
            return true;
        }
        let extensao = cabecalho & 0x04 != 0;
        if cabecalho & 0x02 == 0 {
            return false; // sem tamanho: a OBU vai até o fim
        }
        i += 1 + usize::from(extensao);
        let mut tamanho: usize = 0;
        let mut deslocamento = 0;
        loop {
            let Some(&byte) = dados.get(i) else {
                return false;
            };
            i += 1;
            tamanho |= usize::from(byte & 0x7F) << deslocamento;
            deslocamento += 7;
            if byte & 0x80 == 0 || deslocamento > 56 {
                break;
            }
        }
        i = i.saturating_add(tamanho);
    }
    false
}

/// Alguma unidade NAL (Annex B) cujo primeiro byte de cabeçalho satisfaz `teste`?
fn tem_nal(dados: &[u8], teste: impl Fn(u8) -> bool) -> bool {
    let mut i = 0;
    while i + 3 < dados.len() {
        if dados[i] == 0 && dados[i + 1] == 0 && dados[i + 2] == 1 {
            if teste(dados[i + 3]) {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

/// Converte uma imagem NV12 (vídeo BT.709, de 16 a 235) em RGBA.
///
/// `y` tem `altura` linhas de `passo` bytes; `uv` tem `altura / 2` linhas de `passo` bytes,
/// com U e V intercalados. Só os primeiros `largura` pixels de cada linha são usados.
///
/// Imagens grandes são divididas em faixas de linhas, uma por núcleo do processador (um quadro
/// 4K tem 8,3 milhões de pixels: numa thread só não passaria de ~25 quadros/s).
pub fn nv12_para_rgba(
    y: &[u8],
    uv: &[u8],
    passo: usize,
    largura: usize,
    altura: usize,
    rgba: &mut Vec<u8>,
) {
    let tamanho = largura * altura * 4;
    if rgba.len() != tamanho {
        // Zerado direto pelo sistema (sem preencher byte a byte); todo byte é escrito abaixo.
        *rgba = vec![0; tamanho];
    }
    if tamanho == 0 {
        return;
    }
    let threads = if largura * altura < PIXELS_PARA_DIVIDIR {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAXIMO_DE_THREADS)
    };
    // Faixas com número par de linhas, para cada linha de cor (UV) ficar numa faixa só.
    let linhas_por_faixa = altura.div_ceil(threads).next_multiple_of(2);
    let faixa = |primeira: usize, saida: &mut [u8]| {
        for (n, saida_linha) in saida.chunks_exact_mut(largura * 4).enumerate() {
            let linha = primeira + n;
            let y_linha = &y[linha * passo..linha * passo + largura];
            let uv_linha = &uv[(linha / 2) * passo..(linha / 2) * passo + largura.div_ceil(2) * 2];
            converter_linha(y_linha, uv_linha, saida_linha);
        }
    };
    if threads == 1 {
        faixa(0, rgba);
        return;
    }
    std::thread::scope(|escopo| {
        for (n, saida) in rgba.chunks_mut(linhas_por_faixa * largura * 4).enumerate() {
            let faixa = &faixa;
            escopo.spawn(move || faixa(n * linhas_por_faixa, saida));
        }
    });
}

/// Abaixo disto (~ 640 × 400) a imagem é convertida numa thread só.
const PIXELS_PARA_DIVIDIR: usize = 256_000;
const MAXIMO_DE_THREADS: usize = 8;

/// Uma linha: os pixels vão de dois em dois, que dividem o mesmo U e V.
fn converter_linha(y: &[u8], uv: &[u8], saida: &mut [u8]) {
    let (pares_saida, resto_saida) = saida.as_chunks_mut::<8>();
    let (pares_y, resto_y) = y.as_chunks::<2>();
    let pares_uv = uv.as_chunks::<2>().0;
    for ((pixels, lumas), cor) in pares_saida.iter_mut().zip(pares_y).zip(pares_uv) {
        let (r, g, b) = crominancia(cor);
        pixels[..4].copy_from_slice(&pixel(lumas[0], r, g, b));
        pixels[4..].copy_from_slice(&pixel(lumas[1], r, g, b));
    }
    // Largura ímpar: o último pixel usa o último par de cor.
    if let (Some(&luma), Some(cor)) = (resto_y.first(), pares_uv.get(pares_y.len())) {
        let (r, g, b) = crominancia(cor);
        resto_saida.copy_from_slice(&pixel(luma, r, g, b));
    }
}

/// Parte de R, G e B que vem da cor (U, V). Coeficientes BT.709 em ponto fixo (× 256).
#[inline(always)]
fn crominancia(uv: &[u8; 2]) -> (i32, i32, i32) {
    let u = i32::from(uv[0]) - 128;
    let v = i32::from(uv[1]) - 128;
    (459 * v + 128, -55 * u - 136 * v + 128, 541 * u + 128)
}

#[inline(always)]
fn pixel(luma: u8, r: i32, g: i32, b: i32) -> [u8; 4] {
    let c = (i32::from(luma) - 16) * 298;
    [
        ((c + r) >> 8).clamp(0, 255) as u8,
        ((c + g) >> 8).clamp(0, 255) as u8,
        ((c + b) >> 8).clamp(0, 255) as u8,
        255,
    ]
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn acha_quadro_chave() {
        use CodecDeVideo::*;
        assert!(tem_quadro_chave(
            H264,
            &[0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 9]
        ));
        assert!(!tem_quadro_chave(H264, &[0, 0, 0, 1, 0x41, 1, 2, 3]));
        assert!(!tem_quadro_chave(H264, &[0, 0, 1]));
        // HEVC: VPS (32) + IDR_W_RADL (19) é chave; TRAIL_R (1) não.
        assert!(tem_quadro_chave(
            H265,
            &[0, 0, 0, 1, 0x40, 1, 9, 0, 0, 1, 0x26, 1, 7]
        ));
        assert!(!tem_quadro_chave(H265, &[0, 0, 0, 1, 0x02, 1, 7]));
        // AV1: delimitador temporal, cabeçalho de sequência, quadro.
        assert!(tem_quadro_chave(Av1, &[0x12, 0, 0x0A, 2, 1, 2, 0x32, 1, 5]));
        assert!(!tem_quadro_chave(Av1, &[0x12, 0, 0x32, 3, 1, 2, 3]));
        assert!(!tem_quadro_chave(Av1, &[0x32, 0xFF]));
    }

    #[test]
    fn cores_basicas() {
        // 2 × 2 pixels: preto, branco, cinza médio e vermelho puro (valores BT.709 de vídeo).
        let mut rgba = Vec::new();
        let y = [16, 235, 126, 63];
        let uv = [128, 128];
        nv12_para_rgba(&y, &uv, 2, 2, 2, &mut rgba);
        assert_eq!(&rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(&rgba[4..8], &[255, 255, 255, 255]);
        assert!((127..=129).contains(&rgba[8]));

        let y = [63];
        let uv = [102, 240];
        nv12_para_rgba(&y, &uv, 2, 1, 1, &mut rgba);
        assert!(rgba[0] > 245 && rgba[1] < 10 && rgba[2] < 10, "{rgba:?}");
    }

    /// A conversão em faixas (várias threads, de dois em dois pixels) dá o mesmo que a conta
    /// simples pixel a pixel, inclusive com largura e altura ímpares e passo maior que a largura.
    #[test]
    fn faixas_dao_o_mesmo_que_pixel_a_pixel() {
        let (largura, altura, passo): (usize, usize, usize) = (1281, 723, 1344);
        let mut semente = 12345u32;
        let mut aleatorio = || {
            semente = semente.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (semente >> 16) as u8
        };
        let y: Vec<u8> = (0..passo * altura).map(|_| aleatorio()).collect();
        let uv: Vec<u8> = (0..passo * altura.div_ceil(2))
            .map(|_| aleatorio())
            .collect();
        let mut rgba = Vec::new();
        nv12_para_rgba(&y, &uv, passo, largura, altura, &mut rgba);
        assert_eq!(rgba.len(), largura * altura * 4);
        for linha in 0..altura {
            for x in 0..largura {
                let luma = y[linha * passo + x];
                let u = i32::from(uv[(linha / 2) * passo + (x & !1)]) - 128;
                let v = i32::from(uv[(linha / 2) * passo + (x & !1) + 1]) - 128;
                let c = (i32::from(luma) - 16) * 298;
                let esperado = [
                    ((c + 459 * v + 128) >> 8).clamp(0, 255) as u8,
                    ((c - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as u8,
                    ((c + 541 * u + 128) >> 8).clamp(0, 255) as u8,
                    255,
                ];
                let i = (linha * largura + x) * 4;
                assert_eq!(rgba[i..i + 4], esperado, "pixel {x}, {linha}");
            }
        }
    }
}
