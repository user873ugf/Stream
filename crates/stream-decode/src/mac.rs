//! Decodificação de vídeo no macOS com o VideoToolbox (H.264 e HEVC, na placa de vídeo quando
//! o Mac tem; senão no processador). AV1 fica de fora: quem transmite escolhe outro codec.
//!
//! O vídeo chega em Annex B. Os cabeçalhos (VPS/SPS/PPS) viram a descrição do formato (e uma
//! sessão nova quando mudam); o resto vira uma amostra com o tamanho antes de cada NAL. A imagem
//! sai em NV12 e vira RGBA com `nv12_para_rgba`, como no Windows.

use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoCodecType,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, kCMBlockBufferAssureMemoryNowFlag,
    kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession, VTIsHardwareDecodeSupported,
    kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder,
};

use crate::{CodecDeVideo, QuadroDecodificado, nv12_para_rgba};

type Resultado<T> = Result<T, String>;

fn tipo_do_codec(codec: CodecDeVideo) -> Option<CMVideoCodecType> {
    match codec {
        CodecDeVideo::H264 => Some(kCMVideoCodecType_H264),
        CodecDeVideo::H265 => Some(kCMVideoCodecType_HEVC),
        CodecDeVideo::Av1 => None,
    }
}

/// O VideoToolbox decodifica H.264 e HEVC em qualquer Mac com macOS 10.13 ou mais novo.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    vec![CodecDeVideo::H265, CodecDeVideo::H264]
}

/// Separa as unidades NAL de um trecho Annex B (sem os códigos de início).
fn unidades_nal(dados: &[u8]) -> Vec<&[u8]> {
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
            while fim > ini && dados[fim - 1] == 0 && inicios.get(n + 1).is_some() {
                fim -= 1;
            }
            &dados[ini..fim]
        })
        .filter(|nal| !nal.is_empty())
        .collect()
}

/// Que tipo de NAL é, para este codec.
enum Nal {
    /// Cabeçalho (VPS/SPS/PPS), com a posição na lista que a descrição do formato espera.
    Parametro(usize),
    /// Delimitador ou outro que o VideoToolbox não precisa.
    Ignorar,
    Imagem,
}

fn classificar(codec: CodecDeVideo, nal: &[u8]) -> Nal {
    match codec {
        CodecDeVideo::H265 => match (nal[0] >> 1) & 0x3F {
            32 => Nal::Parametro(0),
            33 => Nal::Parametro(1),
            34 => Nal::Parametro(2),
            35 => Nal::Ignorar,
            _ => Nal::Imagem,
        },
        _ => match nal[0] & 0x1F {
            7 => Nal::Parametro(0),
            8 => Nal::Parametro(1),
            9 => Nal::Ignorar,
            _ => Nal::Imagem,
        },
    }
}

/// Imagem que o bloco de saída deixa para quem chamou.
type Saida = Arc<Mutex<Option<QuadroDecodificado>>>;

pub struct Motor {
    codec: CodecDeVideo,
    /// Cabeçalhos da sessão atual (VPS, SPS, PPS).
    parametros: Vec<Vec<u8>>,
    formato: Option<CFRetained<CMFormatDescription>>,
    sessao: Option<CFRetained<VTDecompressionSession>>,
    saida: Saida,
    na_placa: bool,
}

// SAFETY: a sessão do VideoToolbox e a descrição do formato podem ser usadas de qualquer thread;
// o Motor só é usado pela thread do decodificador.
unsafe impl Send for Motor {}

impl Motor {
    pub fn abrir(codec: CodecDeVideo) -> Resultado<Self> {
        let tipo = tipo_do_codec(codec).ok_or("o macOS não decodifica AV1 nesta versão")?;
        Ok(Self {
            codec,
            parametros: Vec::new(),
            formato: None,
            sessao: None,
            saida: Arc::new(Mutex::new(None)),
            // SAFETY: consulta simples do VideoToolbox.
            na_placa: unsafe { VTIsHardwareDecodeSupported(tipo) },
        })
    }

    pub fn nome(&self) -> String {
        format!("VideoToolbox {}", self.codec.nome())
    }

    pub fn na_placa(&self) -> bool {
        self.na_placa
    }

    /// Cria a descrição do formato e a sessão para estes cabeçalhos.
    fn preparar(&mut self, parametros: Vec<Vec<u8>>) -> Resultado<()> {
        if let Some(sessao) = self.sessao.take() {
            // SAFETY: sessão válida; termina o que estiver pendente e fecha.
            unsafe {
                sessao.wait_for_asynchronous_frames();
                sessao.invalidate();
            }
        }
        self.formato = None;
        let ponteiros: Vec<NonNull<u8>> = parametros
            .iter()
            .map(|p| NonNull::new(p.as_ptr().cast_mut()).unwrap_or(NonNull::dangling()))
            .collect();
        let tamanhos: Vec<usize> = parametros.iter().map(Vec::len).collect();
        let mut formato: *const CMFormatDescription = ptr::null();
        // SAFETY: `ponteiros` e `tamanhos` descrevem os cabeçalhos guardados em `parametros`,
        // válidos durante a chamada; `formato` recebe uma referência nossa (+1).
        let status = unsafe {
            let ponteiros = NonNull::new(ponteiros.as_ptr().cast_mut()).ok_or("sem cabeçalhos")?;
            let tamanhos = NonNull::new(tamanhos.as_ptr().cast_mut()).ok_or("sem cabeçalhos")?;
            match self.codec {
                CodecDeVideo::H265 => CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                    None,
                    parametros.len(),
                    ponteiros,
                    tamanhos,
                    4,
                    None,
                    NonNull::from(&mut formato),
                ),
                _ => CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    None,
                    parametros.len(),
                    ponteiros,
                    tamanhos,
                    4,
                    NonNull::from(&mut formato),
                ),
            }
        };
        let formato = NonNull::new(formato.cast_mut())
            .filter(|_| status == 0)
            .ok_or_else(|| format!("cabeçalho de vídeo inválido (erro {status})"))?;
        // SAFETY: veio de uma função "Create" (+1).
        let formato = unsafe { CFRetained::from_raw(formato) };

        let sim: &CFType = CFBoolean::new(true);
        let nv12 = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
        let vazio = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: constantes do VideoToolbox e do CoreVideo.
        let (placa, formato_chave, iosurface) = unsafe {
            (
                kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder,
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
            )
        };
        let especificacao = CFDictionary::<CFString, CFType>::from_slices(&[placa], &[sim]);
        let atributos = CFDictionary::<CFString, CFType>::from_slices(
            &[formato_chave, iosurface],
            &[&nv12, &vazio],
        );
        let mut sessao: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: descrição e dicionários válidos; sem callback porque cada quadro leva o próprio
        // bloco de saída; `sessao` recebe uma referência nossa (+1).
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &formato,
                Some(especificacao.as_opaque()),
                Some(atributos.as_opaque()),
                ptr::null(),
                NonNull::from(&mut sessao),
            )
        };
        let sessao = NonNull::new(sessao)
            .filter(|_| status == 0)
            .ok_or_else(|| format!("o VideoToolbox não abriu o decodificador (erro {status})"))?;
        // SAFETY: veio de uma função "Create" (+1).
        self.sessao = Some(unsafe { CFRetained::from_raw(sessao) });
        self.formato = Some(formato);
        self.parametros = parametros;
        Ok(())
    }

    pub fn decodificar(
        &mut self,
        dados: &[u8],
        tempo_100ns: i64,
        saida: &mut dyn FnMut(QuadroDecodificado),
    ) -> Resultado<()> {
        let mut novos: Vec<Option<Vec<u8>>> = vec![None; 3];
        let mut avcc = Vec::with_capacity(dados.len() + 16);
        for nal in unidades_nal(dados) {
            match classificar(self.codec, nal) {
                Nal::Parametro(i) => {
                    if novos[i].is_none() {
                        novos[i] = Some(nal.to_vec());
                    }
                }
                Nal::Ignorar => {}
                Nal::Imagem => {
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
            }
        }
        let quantos = if self.codec == CodecDeVideo::H265 {
            3
        } else {
            2
        };
        if novos[..quantos].iter().all(Option::is_some) {
            let novos: Vec<Vec<u8>> = novos.into_iter().take(quantos).flatten().collect();
            if novos != self.parametros || self.sessao.is_none() {
                self.preparar(novos)?;
            }
        }
        let (Some(sessao), Some(formato)) = (&self.sessao, &self.formato) else {
            return Err("esperando o cabeçalho do vídeo".into());
        };
        if avcc.is_empty() {
            return Ok(());
        }
        let amostra = amostra(&avcc, formato, tempo_100ns)?;

        let s = Arc::clone(&self.saida);
        let bloco = RcBlock::new(
            move |status: i32,
                  _flags: VTDecodeInfoFlags,
                  imagem: *mut CVImageBuffer,
                  _tempo: CMTime,
                  _duracao: CMTime| {
                if status == 0
                    // SAFETY: quando não nula, a imagem é válida durante a chamada do bloco.
                    && let Some(imagem) = unsafe { imagem.as_ref() }
                    && let Some(quadro) = para_rgba(imagem)
                {
                    *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(quadro);
                }
            },
        );
        // SAFETY: sessão, amostra e bloco válidos. Sem a opção assíncrona, a imagem sai antes de
        // a chamada voltar; `wait_for_asynchronous_frames` garante isso.
        let status = unsafe {
            let status = sessao.decode_frame_with_output_handler(
                &amostra,
                VTDecodeFrameFlags(0),
                ptr::null_mut(),
                RcBlock::as_ptr(&bloco),
            );
            sessao.wait_for_asynchronous_frames();
            status
        };
        if status != 0 {
            // A sessão pode ter sido invalidada (o Mac dormiu, a placa mudou): abre outra no
            // próximo quadro-chave.
            self.parametros.clear();
            return Err(format!("o decodificador recusou o quadro (erro {status})"));
        }
        if let Some(quadro) = self.saida.lock().unwrap_or_else(|e| e.into_inner()).take() {
            saida(quadro);
        }
        Ok(())
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        if let Some(sessao) = self.sessao.take() {
            // SAFETY: sessão válida.
            unsafe {
                sessao.wait_for_asynchronous_frames();
                sessao.invalidate();
            }
        }
    }
}

/// Uma amostra do CoreMedia com os dados (NALs com tamanho na frente) copiados.
fn amostra(
    avcc: &[u8],
    formato: &CMFormatDescription,
    tempo_100ns: i64,
) -> Resultado<CFRetained<CMSampleBuffer>> {
    let mut bloco: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: pede ao CoreMedia um bloco novo de `avcc.len()` bytes (memória dele, já alocada);
    // `bloco` recebe uma referência nossa (+1).
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            avcc.len(),
            None,
            ptr::null(),
            0,
            avcc.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut bloco),
        )
    };
    let bloco = NonNull::new(bloco)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("sem memória para o quadro (erro {status})"))?;
    // SAFETY: veio de uma função "Create" (+1).
    let bloco = unsafe { CFRetained::<CMBlockBuffer>::from_raw(bloco) };
    // SAFETY: copia `avcc.len()` bytes de `avcc` para o bloco, que tem esse tamanho.
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(NonNull::from(avcc).cast(), &bloco, 0, avcc.len())
    };
    if status != 0 {
        return Err(format!("não deu para copiar o quadro (erro {status})"));
    }
    let tamanho = avcc.len();
    // SAFETY: constante e construtor simples de CMTime.
    let (invalido, pts) = unsafe {
        (
            objc2_core_media::kCMTimeInvalid,
            CMTime::new(tempo_100ns, 10_000_000),
        )
    };
    let tempo = objc2_core_media::CMSampleTimingInfo {
        duration: invalido,
        presentationTimeStamp: pts,
        decodeTimeStamp: invalido,
    };
    let mut amostra: *mut CMSampleBuffer = ptr::null_mut();
    // SAFETY: bloco, formato, tempo e tamanho válidos durante a chamada; `amostra` recebe uma
    // referência nossa (+1).
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(&bloco),
            Some(formato),
            1,
            1,
            &tempo,
            1,
            &tamanho,
            NonNull::from(&mut amostra),
        )
    };
    let amostra = NonNull::new(amostra)
        .filter(|_| status == 0)
        .ok_or_else(|| format!("não deu para montar o quadro (erro {status})"))?;
    // SAFETY: veio de uma função "Create" (+1).
    Ok(unsafe { CFRetained::from_raw(amostra) })
}

/// Lê a imagem NV12 do VideoToolbox e converte para RGBA.
fn para_rgba(imagem: &CVImageBuffer) -> Option<QuadroDecodificado> {
    if CVPixelBufferGetPlaneCount(imagem) != 2 {
        return None;
    }
    // SAFETY: trava a memória da imagem só para leitura; destravada logo abaixo.
    if unsafe { CVPixelBufferLockBaseAddress(imagem, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let largura = CVPixelBufferGetWidth(imagem);
    let altura = CVPixelBufferGetHeight(imagem);
    let (y, uv) = (
        CVPixelBufferGetBaseAddressOfPlane(imagem, 0),
        CVPixelBufferGetBaseAddressOfPlane(imagem, 1),
    );
    let (passo_y, passo_uv) = (
        CVPixelBufferGetBytesPerRowOfPlane(imagem, 0),
        CVPixelBufferGetBytesPerRowOfPlane(imagem, 1),
    );
    let quadro = (!y.is_null() && !uv.is_null()).then(|| {
        let linhas_uv = altura.div_ceil(2);
        // SAFETY: com a imagem travada, cada plano tem as linhas de `passo` bytes informadas
        // pelo CoreVideo (Y: `altura` linhas; UV: metade).
        let (y, uv) = unsafe {
            (
                std::slice::from_raw_parts(y.cast::<u8>(), passo_y * altura),
                std::slice::from_raw_parts(uv.cast::<u8>(), passo_uv * linhas_uv),
            )
        };
        // `nv12_para_rgba` espera o mesmo passo nos dois planos.
        let uv_copiado;
        let uv = if passo_uv == passo_y {
            uv
        } else {
            let mut v = vec![0u8; passo_y * linhas_uv];
            let n = passo_uv.min(passo_y);
            for l in 0..linhas_uv {
                v[l * passo_y..l * passo_y + n]
                    .copy_from_slice(&uv[l * passo_uv..l * passo_uv + n]);
            }
            uv_copiado = v;
            &uv_copiado
        };
        let mut rgba = Vec::new();
        nv12_para_rgba(y, uv, passo_y, largura, altura, &mut rgba);
        QuadroDecodificado {
            largura: largura as u32,
            altura: altura as u32,
            rgba,
        }
    });
    // SAFETY: destrava o que foi travado acima, com a mesma opção.
    unsafe { CVPixelBufferUnlockBaseAddress(imagem, CVPixelBufferLockFlags::ReadOnly) };
    quadro
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn separa_cabecalhos_do_h264() {
        let dados = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3];
        let tipos: Vec<_> = unidades_nal(&dados)
            .into_iter()
            .map(|n| classificar(CodecDeVideo::H264, n))
            .collect();
        assert!(matches!(
            tipos.as_slice(),
            [Nal::Parametro(0), Nal::Parametro(1), Nal::Imagem]
        ));
    }
}
