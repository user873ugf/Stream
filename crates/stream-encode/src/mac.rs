//! Codificação de vídeo no macOS com o VideoToolbox.
//!
//! - H.264: encoder da placa (Apple Silicon e Macs Intel), com o encoder do processador da
//!   própria Apple como reserva. HEVC: só na placa (Apple Silicon ou Macs Intel com chip T2).
//!   O VideoToolbox não codifica AV1.
//! - Cada quadro BGRA da captura passa por uma `VTPixelTransferSession` (na placa de vídeo), que
//!   reduz para o tamanho de envio com faixas pretas e converte para NV12, direto num buffer do
//!   pool da sessão de codificação.
//! - A saída do VideoToolbox vem no formato do .mp4 (tamanho antes de cada NAL, cabeçalhos na
//!   descrição do formato); aqui ela vira Annex B, com VPS/SPS/PPS na frente de cada quadro-chave.

use std::ffi::c_int;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoCodecType,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex, kCMTimeInvalid, kCMVideoCodecType_H264,
    kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferPool, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTPixelTransferSession, VTSessionCopyProperty,
    VTSessionSetProperty, kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ColorPrimaries,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
    kVTCompressionPropertyKey_YCbCrMatrix, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
    kVTPixelTransferPropertyKey_DestinationTransferFunction,
    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kVTPixelTransferPropertyKey_ScalingMode,
    kVTProfileLevel_H264_ConstrainedHigh_AutoLevel, kVTProfileLevel_H264_High_AutoLevel,
    kVTProfileLevel_HEVC_Main_AutoLevel, kVTScalingMode_Letterbox,
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};
use stream_capture::{ConsumidorGpu, QuadroGpu};

use crate::{
    CodecDeVideo, Config, Destino, Pacote, Painel, Versao, bitrate_para, tamanho_de_envio,
};

pub use crate::gravador_mp4::GravadorSistema;

type Resultado<T> = Result<T, String>;

/// Quadros entregues ao VideoToolbox que ainda não saíram: mais que isso é atraso.
const MAXIMO_NA_FILA: u32 = 3;

fn tipo_do_codec(codec: CodecDeVideo) -> Option<CMVideoCodecType> {
    match codec {
        CodecDeVideo::H264 => Some(kCMVideoCodecType_H264),
        CodecDeVideo::H265 => Some(kCMVideoCodecType_HEVC),
        CodecDeVideo::Av1 => None,
    }
}

fn numero(v: i32) -> CFRetained<CFNumber> {
    CFNumber::new_i32(v)
}

/// Dicionário CF com chaves de texto e valores de qualquer tipo.
fn dicionario(pares: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let chaves: Vec<&CFString> = pares.iter().map(|(k, _)| *k).collect();
    let valores: Vec<&CFType> = pares.iter().map(|(_, v)| *v).collect();
    CFDictionary::from_slices(&chaves, &valores)
}

/// Cria uma sessão de codificação. `placa`: exigir o encoder da placa de vídeo.
fn criar_sessao(
    codec: CodecDeVideo,
    largura: u32,
    altura: u32,
    placa: bool,
) -> Resultado<CFRetained<VTCompressionSession>> {
    let tipo = tipo_do_codec(codec).ok_or("o macOS não codifica AV1")?;
    let sim: &CFType = CFBoolean::new(true);
    // SAFETY: as chaves são constantes do VideoToolbox e do CoreVideo.
    let (exige_placa, baixa_latencia, formato, l, a, iosurface) = unsafe {
        (
            kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
            kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
            kCVPixelBufferIOSurfacePropertiesKey,
        )
    };
    let mut especificacao: Vec<(&CFString, &CFType)> = Vec::new();
    if placa {
        especificacao.push((exige_placa, sim));
    }
    if codec == CodecDeVideo::H264 {
        // Controle de taxa de baixa latência (macOS 11.3+): menos atraso no encoder.
        especificacao.push((baixa_latencia, sim));
    }
    let especificacao = dicionario(&especificacao);
    let nv12 = numero(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
    let (nl, na) = (numero(largura as i32), numero(altura as i32));
    let vazio = CFDictionary::<CFString, CFType>::empty();
    let atributos = dicionario(&[(formato, &nv12), (l, &nl), (a, &na), (iosurface, &vazio)]);
    let mut sessao: *mut VTCompressionSession = ptr::null_mut();
    // SAFETY: os dicionários são válidos durante a chamada; sem callback porque cada quadro
    // leva o próprio bloco de saída; `sessao` recebe uma referência nossa (+1).
    let status = unsafe {
        VTCompressionSession::create(
            None,
            largura as i32,
            altura as i32,
            tipo,
            Some(especificacao.as_opaque()),
            Some(atributos.as_opaque()),
            None,
            None,
            ptr::null_mut(),
            NonNull::from(&mut sessao),
        )
    };
    let sessao = NonNull::new(sessao)
        .filter(|_| status == 0)
        .ok_or_else(|| {
            format!(
                "o VideoToolbox não abriu o encoder {} (erro {status})",
                codec.nome()
            )
        })?;
    // SAFETY: a sessão veio de uma função "Create" (já com +1), então é nossa.
    Ok(unsafe { CFRetained::from_raw(sessao) })
}

fn propriedade(sessao: &VTCompressionSession, chave: &CFString, valor: &CFType) -> i32 {
    // SAFETY: sessão válida; chave e valor são objetos CF válidos do tipo que a chave espera.
    unsafe { VTSessionSetProperty(sessao, chave, Some(valor)) }
}

/// Codecs que este Mac codifica: abre e fecha uma sessão pequena de cada um.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    let mut codecs = Vec::new();
    for codec in [CodecDeVideo::H265, CodecDeVideo::H264] {
        // HEVC só na placa; H.264 também serve o do processador.
        let sessao = criar_sessao(codec, 1280, 720, true).or_else(|e| {
            if codec == CodecDeVideo::H264 {
                criar_sessao(codec, 1280, 720, false)
            } else {
                Err(e)
            }
        });
        if let Ok(sessao) = sessao {
            // SAFETY: sessão válida, fechada antes de ser solta.
            unsafe { sessao.invalidate() };
            codecs.push(codec);
        }
    }
    codecs
}

/// O que o bloco de saída de cada quadro precisa.
struct Saida {
    versao: Versao,
    destino: Mutex<Destino>,
    painel: Painel,
    na_fila: AtomicU32,
}

struct Motor {
    sessao: CFRetained<VTCompressionSession>,
    transferencia: CFRetained<VTPixelTransferSession>,
    pool: CFRetained<CVPixelBufferPool>,
    /// Tamanho da imagem da captura para a qual a sessão foi aberta.
    origem: (u32, u32),
    duracao: CMTime,
    /// Taxa ideal para o tamanho e taxa em uso.
    ideal: u32,
    bitrate: u32,
}

// SAFETY: as sessões do VideoToolbox e o pool do CoreVideo podem ser usados de qualquer thread
// (uma de cada vez, como aqui: o Motor só é usado pela thread que recebe os quadros).
unsafe impl Send for Motor {}

impl Motor {
    fn abrir(config: Config, origem: (u32, u32), saida: &Saida) -> Resultado<Self> {
        let (largura, altura) = tamanho_de_envio(origem.0, origem.1, config.resolucao.caixa());
        let fps = config.quadros_por_segundo.max(1);
        let ideal = bitrate_para(largura, altura, fps);
        let bitrate = saida.painel.bitrate(ideal);
        let sessao = match criar_sessao(config.codec, largura, altura, true) {
            Ok(s) => s,
            Err(_) if config.codec == CodecDeVideo::H264 => {
                criar_sessao(config.codec, largura, altura, false)?
            }
            Err(e) => return Err(e),
        };
        let sim: &CFType = CFBoolean::new(true);
        let nao: &CFType = CFBoolean::new(false);
        // SAFETY: constantes do VideoToolbox.
        unsafe {
            propriedade(&sessao, kVTCompressionPropertyKey_RealTime, sim);
            propriedade(&sessao, kVTCompressionPropertyKey_AllowFrameReordering, nao);
            // H.264: "Constrained High" (High sem quadros B), o que o modo de baixa latência
            // aceita; se o encoder recusar, High.
            let perfis = match config.codec {
                CodecDeVideo::H265 => vec![kVTProfileLevel_HEVC_Main_AutoLevel],
                _ => vec![
                    kVTProfileLevel_H264_ConstrainedHigh_AutoLevel,
                    kVTProfileLevel_H264_High_AutoLevel,
                ],
            };
            for perfil in perfis {
                if propriedade(&sessao, kVTCompressionPropertyKey_ProfileLevel, perfil) == 0 {
                    break;
                }
            }
            // Diz no vídeo que as cores são BT.709 (a conversão abaixo usa a mesma matriz).
            propriedade(
                &sessao,
                kVTCompressionPropertyKey_YCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            );
            propriedade(
                &sessao,
                kVTCompressionPropertyKey_ColorPrimaries,
                kCVImageBufferColorPrimaries_ITU_R_709_2,
            );
            propriedade(
                &sessao,
                kVTCompressionPropertyKey_TransferFunction,
                kCVImageBufferTransferFunction_ITU_R_709_2,
            );
            propriedade(
                &sessao,
                kVTCompressionPropertyKey_ExpectedFrameRate,
                &numero(fps as i32),
            );
            // Um quadro-chave a cada 2 s, além dos pedidos.
            propriedade(
                &sessao,
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                &numero(fps as i32 * 2),
            );
            let status = propriedade(
                &sessao,
                kVTCompressionPropertyKey_AverageBitRate,
                &numero(bitrate as i32),
            );
            if status != 0 {
                return Err(format!("o encoder recusou a taxa de bits (erro {status})"));
            }
        }
        // SAFETY: sessão válida.
        let na_placa = unsafe {
            let mut valor: *const CFType = ptr::null();
            VTSessionCopyProperty(
                &sessao,
                kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                None,
                (&mut valor as *mut *const CFType).cast(),
            ) == 0
                && NonNull::new(valor.cast_mut()).is_some_and(|v| {
                    // SAFETY: "Copy" devolve uma referência nossa (+1) a um CFBoolean.
                    let v: CFRetained<CFType> = CFRetained::from_raw(v);
                    v.downcast_ref::<CFBoolean>().is_some_and(|b| b.as_bool())
                })
        };
        // SAFETY: sessão válida; o pool vive enquanto a sessão existir (guardamos os dois).
        let pool = unsafe { sessao.pixel_buffer_pool() }
            .ok_or("o encoder não deu memória para os quadros")?;

        let mut transferencia: *mut VTPixelTransferSession = ptr::null_mut();
        // SAFETY: `transferencia` recebe uma referência nossa (+1).
        let status =
            unsafe { VTPixelTransferSession::create(None, NonNull::from(&mut transferencia)) };
        let transferencia = NonNull::new(transferencia)
            .filter(|_| status == 0)
            .ok_or_else(|| {
                format!("o VideoToolbox não abriu a conversão de imagem (erro {status})")
            })?;
        // SAFETY: veio de uma função "Create" (+1).
        let transferencia = unsafe { CFRetained::from_raw(transferencia) };
        // SAFETY: chaves e valores são constantes do VideoToolbox e do CoreVideo.
        unsafe {
            VTSessionSetProperty(
                &transferencia,
                kVTPixelTransferPropertyKey_ScalingMode,
                Some(kVTScalingMode_Letterbox),
            );
            // Cores BT.709 (as de vídeo HD), como os outros sistemas decodificam.
            for (chave, valor) in [
                (
                    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                ),
                (
                    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
                (
                    kVTPixelTransferPropertyKey_DestinationTransferFunction,
                    kCVImageBufferTransferFunction_ITU_R_709_2,
                ),
            ] {
                VTSessionSetProperty(&transferencia, chave, Some(valor));
            }
        }

        saida.painel.alterar(|e| {
            e.encoder = Some(format!(
                "VideoToolbox {} ({})",
                config.codec.nome(),
                if na_placa {
                    "placa de vídeo"
                } else {
                    "processador"
                }
            ));
            e.largura = largura;
            e.altura = altura;
            e.quadros_por_segundo = fps;
            e.bitrate_alvo = bitrate;
            e.erro = None;
        });
        Ok(Self {
            sessao,
            transferencia,
            pool,
            origem,
            // SAFETY: construtor simples de CMTime.
            duracao: unsafe { CMTime::new(1, fps as i32) },
            ideal,
            bitrate,
        })
    }

    fn enviar(&mut self, quadro: &QuadroGpu<'_>, saida: &Arc<Saida>) -> Resultado<()> {
        if let Some(nova) = saida.painel.bitrate_novo(self.bitrate, self.ideal) {
            self.bitrate = nova;
            // SAFETY: constante do VideoToolbox.
            let chave = unsafe { kVTCompressionPropertyKey_AverageBitRate };
            if propriedade(&self.sessao, chave, &numero(nova as i32)) == 0 {
                saida.painel.alterar(|e| e.bitrate_alvo = nova);
            }
        }
        if saida.na_fila.load(Ordering::Relaxed) >= MAXIMO_NA_FILA {
            saida.painel.alterar(|e| e.descartados += 1);
            return Ok(());
        }
        let mut destino: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: pool válido; `destino` recebe uma referência nossa (+1).
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut destino))
        };
        let destino = NonNull::new(destino)
            .filter(|_| status == 0)
            .ok_or_else(|| format!("sem memória para o quadro (erro {status})"))?;
        // SAFETY: veio de uma função "Create" (+1).
        let destino = unsafe { CFRetained::<CVPixelBuffer>::from_raw(destino) };
        // SAFETY: as duas imagens são válidas; a conversão termina antes de voltar.
        let status = unsafe { self.transferencia.transfer_image(quadro.imagem, &destino) };
        if status != 0 {
            return Err(format!("a conversão do quadro falhou (erro {status})"));
        }

        let chave = saida.painel.quadro_chave_pedido();
        let opcoes = chave.then(|| {
            // SAFETY: constante do VideoToolbox.
            let k = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
            dicionario(&[(k, CFBoolean::new(true))])
        });
        let tempo = quadro.tempo_100ns;
        let s = Arc::clone(saida);
        let bloco = RcBlock::new(
            move |status: i32, _flags: VTEncodeInfoFlags, amostra: *mut CMSampleBuffer| {
                s.na_fila.fetch_sub(1, Ordering::Relaxed);
                if status != 0 {
                    s.painel
                        .alterar(|e| e.erro = Some(format!("o encoder falhou (erro {status})")));
                    return;
                }
                // SAFETY: quando não nula, a amostra é válida durante a chamada do bloco.
                let Some(amostra) = (unsafe { amostra.as_ref() }) else {
                    // Quadro descartado pelo próprio encoder.
                    s.painel.alterar(|e| e.descartados += 1);
                    return;
                };
                if let Some((dados, chave)) = annex_b(s.versao.codec, amostra) {
                    s.painel.alterar(|e| {
                        e.quadros += 1;
                        e.quadros_chave += u64::from(chave);
                        e.bytes += dados.len() as u64;
                    });
                    let pacote = Pacote {
                        versao: s.versao,
                        dados,
                        tempo_100ns: tempo,
                        chave,
                    };
                    (s.destino.lock().unwrap_or_else(|e| e.into_inner()))(&pacote);
                }
            },
        );
        saida.na_fila.fetch_add(1, Ordering::Relaxed);
        // SAFETY: sessão, imagem, opções e bloco válidos; o VideoToolbox guarda o que precisar
        // (a imagem e o bloco) até o quadro sair.
        let status = unsafe {
            self.sessao.encode_frame_with_output_handler(
                &destino,
                CMTime::new(tempo, 10_000_000),
                self.duracao,
                opcoes.as_ref().map(|o| o.as_opaque()),
                ptr::null_mut(),
                RcBlock::as_ptr(&bloco),
            )
        };
        if status != 0 {
            saida.na_fila.fetch_sub(1, Ordering::Relaxed);
            return Err(format!("o encoder recusou o quadro (erro {status})"));
        }
        Ok(())
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        // SAFETY: sessões válidas; termina os quadros pendentes e fecha.
        unsafe {
            self.sessao.complete_frames(kCMTimeInvalid);
            self.sessao.invalidate();
            self.transferencia.invalidate();
        }
    }
}

/// Parâmetros (VPS, SPS, PPS) guardados na descrição do formato, em ordem.
fn parametros(codec: CodecDeVideo, formato: &CMFormatDescription) -> Vec<Vec<u8>> {
    let ler = |indice: usize, ponteiro: *mut *const u8, tamanho: *mut usize, total: *mut usize| {
        let mut cabecalho: c_int = 0;
        // SAFETY: descrição válida; os ponteiros de saída são válidos ou nulos.
        unsafe {
            match codec {
                CodecDeVideo::H265 => CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                    formato,
                    indice,
                    ponteiro,
                    tamanho,
                    total,
                    &mut cabecalho,
                ),
                _ => CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    formato,
                    indice,
                    ponteiro,
                    tamanho,
                    total,
                    &mut cabecalho,
                ),
            }
        }
    };
    let mut total = 0usize;
    if ler(0, ptr::null_mut(), ptr::null_mut(), &mut total) != 0 {
        return Vec::new();
    }
    (0..total)
        .filter_map(|i| {
            let mut p: *const u8 = ptr::null();
            let mut n = 0usize;
            if ler(i, &mut p, &mut n, ptr::null_mut()) != 0 || p.is_null() {
                return None;
            }
            // SAFETY: o VideoToolbox devolveu `n` bytes em `p`, válidos enquanto a descrição
            // existir; copiamos agora.
            Some(unsafe { std::slice::from_raw_parts(p, n) }.to_vec())
        })
        .collect()
}

/// NAL de um quadro decodificável sozinho: IDR no H.264, IRAP no HEVC.
fn nal_chave(codec: CodecDeVideo, nal: &[u8]) -> bool {
    match codec {
        CodecDeVideo::H265 => (16..=21).contains(&((nal[0] >> 1) & 0x3F)),
        _ => nal[0] & 0x1F == 5,
    }
}

/// Converte a saída do VideoToolbox (NALs com 4 bytes de tamanho) para Annex B.
fn annex_b(codec: CodecDeVideo, amostra: &CMSampleBuffer) -> Option<(Vec<u8>, bool)> {
    // SAFETY: amostra válida durante a chamada; os dados são copiados.
    let (bruto, formato) = unsafe {
        let bloco = amostra.data_buffer()?;
        let tamanho = bloco.data_length();
        let mut bruto = vec![0u8; tamanho];
        let destino = NonNull::new(bruto.as_mut_ptr().cast())?;
        if bloco.copy_data_bytes(0, tamanho, destino) != 0 {
            return None;
        }
        (bruto, amostra.format_description())
    };
    let mut nals = Vec::new();
    let mut i = 0;
    while i + 4 <= bruto.len() {
        let n = u32::from_be_bytes([bruto[i], bruto[i + 1], bruto[i + 2], bruto[i + 3]]) as usize;
        i += 4;
        if n == 0 || i + n > bruto.len() {
            break;
        }
        nals.push(&bruto[i..i + n]);
        i += n;
    }
    let chave = nals.iter().any(|nal| nal_chave(codec, nal));
    let mut dados = Vec::with_capacity(bruto.len() + 128);
    if chave && let Some(formato) = formato {
        for p in parametros(codec, &formato) {
            dados.extend_from_slice(&[0, 0, 0, 1]);
            dados.extend_from_slice(&p);
        }
    }
    for nal in nals {
        dados.extend_from_slice(&[0, 0, 0, 1]);
        dados.extend_from_slice(nal);
    }
    Some((dados, chave))
}

pub struct Codificador {
    config: Config,
    saida: Arc<Saida>,
    motor: Option<Motor>,
    desistiu: bool,
}

impl Codificador {
    pub fn novo(config: Config, destino: Destino, painel: Painel) -> Self {
        if tipo_do_codec(config.codec).is_none() {
            painel.alterar(|e| e.erro = Some("o macOS não codifica AV1".into()));
        }
        Self {
            config,
            saida: Arc::new(Saida {
                versao: config.versao(),
                destino: Mutex::new(destino),
                painel,
                na_fila: AtomicU32::new(0),
            }),
            motor: None,
            desistiu: tipo_do_codec(config.codec).is_none(),
        }
    }

    fn falhar(&mut self, erro: String) {
        self.motor = None;
        self.desistiu = true;
        self.saida.painel.alterar(|e| e.erro = Some(erro));
    }
}

impl ConsumidorGpu for Codificador {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>) {
        if self.desistiu {
            return;
        }
        let origem = (quadro.largura, quadro.altura);
        // A janela capturada mudou de tamanho: abre de novo para o novo tamanho.
        if self.motor.as_ref().is_some_and(|m| m.origem != origem) {
            self.motor = None;
        }
        if self.motor.is_none() {
            match Motor::abrir(self.config, origem, &self.saida) {
                Ok(m) => {
                    self.motor = Some(m);
                    // O primeiro quadro de uma sessão nova é sempre chave; o pedido pendente
                    // (se houver) vale para ele.
                }
                Err(e) => return self.falhar(e),
            }
        }
        if let Some(motor) = &mut self.motor
            && let Err(e) = motor.enviar(quadro, &self.saida)
        {
            self.saida.painel.alterar(|est| est.erro = Some(e));
        }
    }
}
