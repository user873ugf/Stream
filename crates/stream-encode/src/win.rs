//! Codificação H.264 no Windows com o encoder de hardware da placa, via Media Foundation.
//!
//! Caminho de cada quadro, todo na GPU e no mesmo dispositivo Direct3D 11 da captura:
//! textura BGRA da captura → processador de vídeo do D3D11 (converte para NV12, ajusta o
//! tamanho e mantém a proporção com faixas pretas) → uma de várias texturas NV12 nossas →
//! encoder de hardware (MFT assíncrono). Só os pacotes H.264, pequenos, vêm para a CPU.
//!
//! O encoder roda numa thread própria que atende os eventos do MFT ("quero entrada",
//! "tenho saída"). A thread da captura entrega quadros por uma fila de 1 lugar: se o encoder
//! estiver ocupado, o quadro é descartado em vez de acumular atraso.
//!
//! Todo `unsafe` aqui é chamada de API do Windows; cada bloco diz por que é seguro.

use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use ::windows::Win32::Foundation::{RECT, VARIANT_FALSE, VARIANT_TRUE};
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use ::windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use ::windows::Win32::Graphics::Dxgi::IDXGIDevice;
use ::windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer,
    IMFActivate, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType,
    IMFSample, IMFSinkWriter, IMFTransform, METransformHaveOutput, METransformNeedInput,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NONE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_LITE,
    MFSampleExtension_CleanPoint, MFStartup, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_HARDWARE_VENDOR_ID_Attribute,
    MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoTransferMatrix_BT709,
    eAVEncAV1VProfile_Main_420_8, eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High,
    eAVEncH265VProfile_Main_420_8,
};
use ::windows::Win32::System::Com::CoTaskMemFree;
use ::windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4,
};
use ::windows::core::{GUID, HSTRING, Interface, PWSTR};
use stream_capture::{ConsumidorGpu, QuadroGpu};

use crate::{
    CodecDeVideo, Config, Destino, ErroGravacao, Pacote, Painel, Versao, bitrate_para,
    cabecalho_h264, tamanho_de_envio,
};

/// Subtipo do Media Foundation de cada codec.
fn subtipo(codec: CodecDeVideo) -> GUID {
    match codec {
        CodecDeVideo::Av1 => MFVideoFormat_AV1,
        CodecDeVideo::H265 => MFVideoFormat_HEVC,
        CodecDeVideo::H264 => MFVideoFormat_H264,
    }
}

/// Perfil pedido ao encoder: High no H.264, Main (8 bits, 4:2:0) no HEVC e no AV1.
fn perfil(codec: CodecDeVideo) -> u32 {
    match codec {
        CodecDeVideo::Av1 => eAVEncAV1VProfile_Main_420_8.0 as u32,
        CodecDeVideo::H265 => eAVEncH265VProfile_Main_420_8.0 as u32,
        CodecDeVideo::H264 => eAVEncH264VProfile_High.0 as u32,
    }
}

/// Codecs com encoder de hardware registrado (de qualquer placa do PC).
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    if iniciar_media_foundation().is_err() {
        return Vec::new();
    }
    CodecDeVideo::PREFERENCIA
        .into_iter()
        .filter(|&c| encoders_de_hardware(c).is_ok_and(|lista| !lista.is_empty()))
        .collect()
}

type Resultado<T> = Result<T, String>;

/// Converte um erro do Windows em texto legível.
fn texto(e: ::windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}

/// Liga o Media Foundation uma vez por processo (fica ligado até o fim).
fn iniciar_media_foundation() -> Resultado<()> {
    static RESULTADO: OnceLock<Resultado<()>> = OnceLock::new();
    RESULTADO
        .get_or_init(|| {
            // SAFETY: sem ponteiros; a versão é a do SDK.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
                .map_err(|e| format!("o Media Foundation não iniciou: {}", texto(e)))
        })
        .clone()
}

// ---------------------------------------------------------------- consumidor

pub struct Codificador {
    config: Config,
    destino: Option<Destino>,
    painel: Painel,
    motor: Option<Motor>,
    desistiu: bool,
}

impl Codificador {
    pub fn novo(config: Config, destino: Destino, painel: Painel) -> Self {
        Self {
            config,
            destino: Some(destino),
            painel,
            motor: None,
            desistiu: false,
        }
    }

    fn falhar(&mut self, erro: String) {
        self.motor = None;
        self.desistiu = true;
        self.painel.alterar(|e| e.erro = Some(erro));
    }
}

impl ConsumidorGpu for Codificador {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>) {
        if self.desistiu {
            return;
        }
        if self.motor.is_none() {
            let Some(destino) = self.destino.take() else {
                return;
            };
            match Motor::abrir(quadro, self.config, destino, self.painel.clone()) {
                Ok(motor) => self.motor = Some(motor),
                Err(e) => return self.falhar(e),
            }
        }
        let resultado = match &mut self.motor {
            Some(motor) => motor.enviar(quadro),
            None => return,
        };
        if let Err(e) = resultado {
            self.falhar(e);
        }
    }
}

// ---------------------------------------------------------------- motor

/// Quantas texturas NV12 giram entre o processador de vídeo e o encoder.
const TEXTURAS: usize = 6;

/// Um quadro NV12 pronto para o encoder.
struct Entrada {
    textura: ID3D11Texture2D,
    tempo_100ns: i64,
}

// SAFETY: texturas D3D11 são objetos COM sem afinidade de thread, e o dispositivo tem a
// proteção multithread ligada pela captura.
unsafe impl Send for Entrada {}

/// O encoder aberto, do lado da thread da captura.
struct Motor {
    contexto: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_contexto: ID3D11VideoContext,
    /// Processador para o tamanho de textura de entrada atual (recriado se mudar).
    processador: Option<Processador>,
    texturas: Vec<ID3D11Texture2D>,
    proxima: usize,
    largura: u32,
    altura: u32,
    fila: Option<SyncSender<Entrada>>,
    thread: Option<JoinHandle<()>>,
    painel: Painel,
    // Mantém o gerenciador de dispositivo vivo enquanto o encoder existir.
    _gerenciador: IMFDXGIDeviceManager,
}

struct Processador {
    entrada: (u32, u32),
    enumerador: ID3D11VideoProcessorEnumerator,
    processador: ID3D11VideoProcessor,
    saidas: Vec<ID3D11VideoProcessorOutputView>,
    /// Retângulo útil da fonte da última vez (para refazer o enquadramento se mudar).
    fonte: (u32, u32),
}

impl Motor {
    fn abrir(
        quadro: &QuadroGpu<'_>,
        config: Config,
        destino: Destino,
        painel: Painel,
    ) -> Resultado<Motor> {
        iniciar_media_foundation()?;
        // SAFETY: GetDevice só devolve o dispositivo dono da textura.
        let device: ID3D11Device = unsafe { quadro.textura.GetDevice() }.map_err(texto)?;
        // SAFETY: o contexto imediato do mesmo dispositivo.
        let contexto = unsafe { device.GetImmediateContext() }.map_err(texto)?;
        let video_device: ID3D11VideoDevice = device.cast().map_err(|_| {
            "a placa de vídeo não oferece processamento de vídeo no Direct3D 11".to_string()
        })?;
        let video_contexto: ID3D11VideoContext = contexto.cast().map_err(texto)?;

        let fps = config.quadros_por_segundo.max(1);
        let (largura, altura) =
            tamanho_de_envio(quadro.largura, quadro.altura, config.resolucao.caixa());
        let ideal = bitrate_para(largura, altura, fps);
        let bitrate = painel.bitrate(ideal);

        let texturas = criar_texturas_nv12(&device, largura, altura)?;

        // Gerenciador que entrega o nosso dispositivo ao encoder.
        let mut token = 0u32;
        let mut gerenciador = None;
        // SAFETY: saídas em variáveis locais.
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut gerenciador) }.map_err(texto)?;
        let gerenciador = gerenciador.ok_or("o Media Foundation não criou o gerenciador")?;
        // SAFETY: entrega o dispositivo válido com o token recebido acima.
        unsafe { gerenciador.ResetDevice(&device, token) }.map_err(texto)?;

        let (transform, nome) = abrir_encoder(&device, config.codec)?;
        configurar_encoder(
            &transform,
            &gerenciador,
            config.codec,
            (largura, altura),
            fps,
            bitrate,
        )?;

        painel.alterar(|e| {
            e.encoder = Some(nome);
            e.largura = largura;
            e.altura = altura;
            e.quadros_por_segundo = fps;
            e.bitrate_alvo = bitrate;
            e.erro = None;
        });

        let (fila, recebe) = mpsc::sync_channel::<Entrada>(1);
        let encoder = EncoderThread(transform);
        let painel_thread = painel.clone();
        let duracao = 10_000_000 / i64::from(fps);
        let thread = thread::Builder::new()
            .name("encoder".into())
            .spawn(move || {
                let encoder = encoder;
                if let Err(e) = laco_do_encoder(
                    &encoder.0,
                    config.versao(),
                    recebe,
                    destino,
                    &painel_thread,
                    duracao,
                    (bitrate, ideal),
                ) {
                    painel_thread.alterar(|est| est.erro = Some(e));
                }
                encoder.encerrar();
            })
            .map_err(|e| e.to_string())?;

        Ok(Motor {
            contexto,
            video_device,
            video_contexto,
            processador: None,
            texturas,
            proxima: 0,
            largura,
            altura,
            fila: Some(fila),
            thread: Some(thread),
            painel,
            _gerenciador: gerenciador,
        })
    }

    /// Converte o quadro para NV12 numa das nossas texturas e tenta entregar ao encoder.
    fn enviar(&mut self, quadro: &QuadroGpu<'_>) -> Resultado<()> {
        if self.thread.as_ref().is_some_and(|t| t.is_finished()) {
            return Err(self
                .painel
                .estado()
                .erro
                .unwrap_or_else(|| "o encoder parou".into()));
        }

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` é um destino válido.
        unsafe { quadro.textura.GetDesc(&mut desc) };
        let entrada = (desc.Width, desc.Height);
        if self
            .processador
            .as_ref()
            .is_none_or(|p| p.entrada != entrada)
        {
            self.processador = Some(self.criar_processador(entrada)?);
        }
        let fonte = (quadro.largura, quadro.altura);
        let processador = self.processador.as_mut().ok_or("sem processador")?;
        if processador.fonte != fonte {
            enquadrar(
                &self.video_contexto,
                &processador.processador,
                fonte,
                (self.largura, self.altura),
            );
            processador.fonte = fonte;
        }

        let indice = self.proxima;
        self.proxima = (self.proxima + 1) % self.texturas.len();

        let desc_entrada = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut vista: Option<ID3D11VideoProcessorInputView> = None;
        // SAFETY: textura e enumerador válidos; a vista sai numa Option local.
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                quadro.textura,
                &processador.enumerador,
                &desc_entrada,
                Some(&mut vista),
            )
        }
        .map_err(texto)?;

        let fluxo = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(vista),
            ..Default::default()
        };
        let mut fluxos = [fluxo];
        // SAFETY: processador, vista de saída e fluxo válidos, todos do mesmo dispositivo.
        let blt = unsafe {
            self.video_contexto.VideoProcessorBlt(
                &processador.processador,
                &processador.saidas[indice],
                0,
                &fluxos,
            )
        };
        // Devolve a referência da vista de entrada guardada no ManuallyDrop.
        // SAFETY: cada campo é liberado uma única vez, aqui.
        unsafe { ManuallyDrop::drop(&mut fluxos[0].pInputSurface) };
        blt.map_err(texto)?;

        let entrada = Entrada {
            textura: self.texturas[indice].clone(),
            tempo_100ns: quadro.tempo_100ns,
        };
        match self.fila.as_ref().map(|f| f.try_send(entrada)) {
            Some(Ok(())) | None => {}
            Some(Err(TrySendError::Full(_))) => self.painel.alterar(|e| e.descartados += 1),
            Some(Err(TrySendError::Disconnected(_))) => {
                return Err(self
                    .painel
                    .estado()
                    .erro
                    .unwrap_or_else(|| "o encoder parou".into()));
            }
        }
        // Garante que a conversão vá para a GPU antes do encoder ler a textura.
        // SAFETY: só envia os comandos pendentes do contexto.
        unsafe { self.contexto.Flush() };
        Ok(())
    }

    fn criar_processador(&self, entrada: (u32, u32)) -> Resultado<Processador> {
        let taxa = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let conteudo = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: taxa,
            InputWidth: entrada.0,
            InputHeight: entrada.1,
            OutputFrameRate: taxa,
            OutputWidth: self.largura,
            OutputHeight: self.altura,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: descrição válida, preenchida acima.
        let enumerador = unsafe { self.video_device.CreateVideoProcessorEnumerator(&conteudo) }
            .map_err(texto)?;
        // SAFETY: enumerador válido.
        let processador =
            unsafe { self.video_device.CreateVideoProcessor(&enumerador, 0) }.map_err(texto)?;

        // Cores: entrada RGB de 0 a 255; saída YCbCr BT.709 de 16 a 235 (o padrão de vídeo HD).
        let entrada_cor = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
        let saida_cor = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: (1 << 2) | (1 << 4),
        };
        let preto = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        // SAFETY: só configura o processador recém-criado com valores locais.
        unsafe {
            self.video_contexto
                .VideoProcessorSetStreamColorSpace(&processador, 0, &entrada_cor);
            self.video_contexto
                .VideoProcessorSetOutputColorSpace(&processador, &saida_cor);
            self.video_contexto
                .VideoProcessorSetOutputBackgroundColor(&processador, false, &preto);
            self.video_contexto.VideoProcessorSetStreamFrameFormat(
                &processador,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_contexto
                .VideoProcessorSetStreamAutoProcessingMode(&processador, 0, false);
        }

        let desc_saida = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut saidas = Vec::with_capacity(self.texturas.len());
        for textura in &self.texturas {
            let mut vista = None;
            // SAFETY: textura NV12 nossa, com BIND_RENDER_TARGET; saída numa Option local.
            unsafe {
                self.video_device.CreateVideoProcessorOutputView(
                    textura,
                    &enumerador,
                    &desc_saida,
                    Some(&mut vista),
                )
            }
            .map_err(texto)?;
            saidas.push(vista.ok_or("o Direct3D 11 não criou a vista de saída")?);
        }

        Ok(Processador {
            entrada,
            enumerador,
            processador,
            saidas,
            fonte: (0, 0),
        })
    }
}

// SAFETY: o Motor vive dentro do Copiador da captura, atrás de um Mutex: uma thread por vez.
// Os objetos D3D11 e Media Foundation que ele guarda não têm afinidade de thread, e o
// dispositivo tem a proteção multithread ligada.
unsafe impl Send for Motor {}

impl Drop for Motor {
    fn drop(&mut self) {
        // Fechar a fila faz a thread do encoder terminar.
        drop(self.fila.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Coloca a imagem da fonte centralizada no quadro de saída, mantendo a proporção.
fn enquadrar(
    video_contexto: &ID3D11VideoContext,
    processador: &ID3D11VideoProcessor,
    fonte: (u32, u32),
    saida: (u32, u32),
) {
    let (fl, fa) = (fonte.0.max(1) as f64, fonte.1.max(1) as f64);
    let escala = (saida.0 as f64 / fl).min(saida.1 as f64 / fa);
    let (l, a) = ((fl * escala).round() as i32, (fa * escala).round() as i32);
    let x = (saida.0 as i32 - l) / 2;
    let y = (saida.1 as i32 - a) / 2;
    let origem = RECT {
        left: 0,
        top: 0,
        right: fonte.0 as i32,
        bottom: fonte.1 as i32,
    };
    let destino = RECT {
        left: x,
        top: y,
        right: x + l,
        bottom: y + a,
    };
    // SAFETY: retângulos locais válidos para o processador existente.
    unsafe {
        video_contexto.VideoProcessorSetStreamSourceRect(processador, 0, true, Some(&origem));
        video_contexto.VideoProcessorSetStreamDestRect(processador, 0, true, Some(&destino));
    }
}

fn criar_texturas_nv12(
    device: &ID3D11Device,
    largura: u32,
    altura: u32,
) -> Resultado<Vec<ID3D11Texture2D>> {
    let criar = |bind: u32| -> Resultado<Vec<ID3D11Texture2D>> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: largura,
            Height: altura,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        (0..TEXTURAS)
            .map(|_| {
                let mut textura = None;
                // SAFETY: descrição válida, sem dados iniciais, saída numa Option local.
                unsafe { device.CreateTexture2D(&desc, None, Some(&mut textura)) }
                    .map_err(texto)?;
                textura.ok_or_else(|| "o Direct3D 11 não criou a textura NV12".to_string())
            })
            .collect()
    };
    // Algumas placas exigem o uso "encoder" declarado; outras não aceitam essa marca.
    criar((D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)
        .or_else(|_| criar(D3D11_BIND_RENDER_TARGET.0 as u32))
}

// ---------------------------------------------------------------- encoder (MFT)

/// Os encoders de hardware que recebem NV12 e entregam o codec.
fn encoders_de_hardware(codec: CodecDeVideo) -> Resultado<Vec<IMFActivate>> {
    let entrada = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let saida = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtipo(codec),
    };
    let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut quantos = 0u32;
    // SAFETY: tipos locais; a lista é alocada pelo sistema e liberada abaixo.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&entrada),
            Some(&saida),
            &mut lista,
            &mut quantos,
        )
    }
    .map_err(texto)?;

    let mut ativadores: Vec<IMFActivate> = Vec::with_capacity(quantos as usize);
    if !lista.is_null() {
        for i in 0..quantos as usize {
            // SAFETY: `lista` tem `quantos` itens; cada um é lido (movido) uma única vez.
            if let Some(a) = unsafe { std::ptr::read(lista.add(i)) } {
                ativadores.push(a);
            }
        }
        // SAFETY: libera o vetor alocado pelo MFTEnumEx (os itens já foram movidos).
        unsafe { CoTaskMemFree(Some(lista as *const _)) };
    }
    Ok(ativadores)
}

/// Procura os encoders de hardware do codec e abre o da mesma placa do dispositivo.
fn abrir_encoder(device: &ID3D11Device, codec: CodecDeVideo) -> Resultado<(IMFTransform, String)> {
    let fabricante = fabricante_da_placa(device);
    let mut ativadores = encoders_de_hardware(codec)?;
    if ativadores.is_empty() {
        return Err(format!(
            "nenhum encoder {} de hardware encontrado (atualize o driver da placa de vídeo)",
            codec.nome()
        ));
    }

    // O da mesma placa primeiro (em PCs com duas placas, o encoder tem que ser o da captura).
    ativadores.sort_by_key(|a| {
        let fab = texto_atributo(a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
        u8::from(fabricante.is_none() || fab != fabricante)
    });
    let mut ultimo_erro = String::new();
    for ativador in ativadores {
        let nome = texto_atributo(&ativador, &MFT_FRIENDLY_NAME_Attribute)
            .unwrap_or_else(|| format!("encoder {} da placa", codec.nome()));
        // SAFETY: cria o objeto descrito pelo ativador.
        match unsafe { ativador.ActivateObject::<IMFTransform>() } {
            Ok(t) => return Ok((t, nome)),
            Err(e) => ultimo_erro = format!("{nome}: {}", texto(e)),
        }
    }
    Err(format!("o encoder da placa não abriu: {ultimo_erro}"))
}

/// "VEN_10DE" (NVIDIA), "VEN_1002" (AMD), "VEN_8086" (Intel): igual ao atributo do MFT.
fn fabricante_da_placa(device: &ID3D11Device) -> Option<String> {
    let dxgi: IDXGIDevice = device.cast().ok()?;
    // SAFETY: só consulta o adaptador do dispositivo.
    let desc = unsafe { dxgi.GetAdapter().ok()?.GetDesc().ok()? };
    Some(format!("VEN_{:04X}", desc.VendorId))
}

fn texto_atributo(atributos: &IMFActivate, chave: &GUID) -> Option<String> {
    let mut ptr = PWSTR::null();
    let mut tamanho = 0u32;
    // SAFETY: o sistema aloca o texto; copiamos e liberamos com CoTaskMemFree.
    unsafe {
        atributos
            .GetAllocatedString(chave, &mut ptr, &mut tamanho)
            .ok()?;
        let texto = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0 as *const _));
        texto
    }
}

fn variante_u32(valor: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: valor },
            }),
        },
    }
}

fn variante_bool(valor: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: if valor { VARIANT_TRUE } else { VARIANT_FALSE },
                },
            }),
        },
    }
}

fn tipo_de_video(subtipo: &GUID, largura: u32, altura: u32, fps: u32) -> Resultado<IMFMediaType> {
    // SAFETY: cria um tipo vazio e só grava atributos com chaves e valores locais.
    unsafe {
        let tipo = MFCreateMediaType().map_err(texto)?;
        tipo.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(texto)?;
        tipo.SetGUID(&MF_MT_SUBTYPE, subtipo).map_err(texto)?;
        tipo.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(largura) << 32) | u64::from(altura),
        )
        .map_err(texto)?;
        tipo.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)
            .map_err(texto)?;
        tipo.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)
            .map_err(texto)?;
        tipo.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(texto)?;
        Ok(tipo)
    }
}

fn configurar_encoder(
    transform: &IMFTransform,
    gerenciador: &IMFDXGIDeviceManager,
    codec: CodecDeVideo,
    (largura, altura): (u32, u32),
    fps: u32,
    bitrate: u32,
) -> Resultado<()> {
    // SAFETY: chamadas de configuração do MFT com objetos e valores válidos. A ordem segue a
    // documentação: destravar o modo assíncrono, entregar o dispositivo, tipo de saída, tipo de
    // entrada, opções e só então começar.
    unsafe {
        let atributos: IMFAttributes = transform.GetAttributes().map_err(texto)?;
        atributos
            .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
            .map_err(texto)?;
        let _ = atributos.SetUINT32(&MF_LOW_LATENCY, 1);

        transform
            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gerenciador.as_raw() as usize)
            .map_err(|e| format!("o encoder não aceitou a placa de vídeo: {}", texto(e)))?;

        // Opções antes dos tipos: algumas placas só aceitam o modo de taxa nesse momento.
        if let Ok(api) = transform.cast::<ICodecAPI>() {
            let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &variante_bool(true));
            let _ = api.SetValue(
                &CODECAPI_AVEncCommonRateControlMode,
                &variante_u32(eAVEncCommonRateControlMode_CBR.0 as u32),
            );
            let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variante_u32(bitrate));
            // Um quadro-chave a cada 2 s: quem entra no meio começa a ver logo.
            let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &variante_u32(fps * 2));
            // Sem quadros B (eles atrasam a imagem).
            let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &variante_u32(0));
        }

        let saida = tipo_de_video(&subtipo(codec), largura, altura, fps)?;
        saida
            .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
            .map_err(texto)?;
        saida
            .SetUINT32(&MF_MT_MPEG2_PROFILE, perfil(codec))
            .map_err(texto)?;
        if transform.SetOutputType(0, &saida, 0).is_err() {
            // Alguns encoders AV1 e HEVC não aceitam o perfil escrito: deixa o padrão deles.
            saida.DeleteItem(&MF_MT_MPEG2_PROFILE).map_err(texto)?;
            transform
                .SetOutputType(0, &saida, 0)
                .map_err(|e| format!("o encoder recusou {largura} × {altura}: {}", texto(e)))?;
        }

        let entrada = tipo_de_video(&MFVideoFormat_NV12, largura, altura, fps)?;
        let _ = entrada.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = entrada.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
        transform
            .SetInputType(0, &entrada, 0)
            .map_err(|e| format!("o encoder recusou a entrada NV12: {}", texto(e)))?;

        transform
            .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
            .map_err(texto)?;
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
            .map_err(texto)?;
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
            .map_err(texto)?;
    }
    Ok(())
}

/// O MFT, levado para a thread do encoder.
struct EncoderThread(IMFTransform);

// SAFETY: os encoders de hardware são MFTs assíncronos, feitos para serem usados de outra
// thread; depois de criado, só a thread do encoder mexe nele.
unsafe impl Send for EncoderThread {}

impl EncoderThread {
    fn encerrar(self) {
        // SAFETY: avisa o fim do fluxo e solta o encoder; erros aqui não importam mais.
        unsafe {
            let _ = self.0.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.0.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.0.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            if let Ok(desligar) = self
                .0
                .cast::<::windows::Win32::Media::MediaFoundation::IMFShutdown>()
            {
                let _ = desligar.Shutdown();
            }
        }
    }
}

/// Atende os eventos do encoder até a fila de quadros fechar.
fn laco_do_encoder(
    transform: &IMFTransform,
    versao: Versao,
    fila: Receiver<Entrada>,
    mut destino: Destino,
    painel: &Painel,
    duracao: i64,
    (mut bitrate, ideal): (u32, u32),
) -> Resultado<()> {
    let eventos: IMFMediaEventGenerator = transform.cast().map_err(texto)?;
    let api: Option<ICodecAPI> = transform.cast().ok();
    loop {
        // SAFETY: espera o próximo evento do encoder (bloqueia esta thread, que é só dele).
        let evento = unsafe { eventos.GetEvent(MF_EVENT_FLAG_NONE) }.map_err(texto)?;
        // SAFETY: lê o tipo do evento recebido.
        let tipo = unsafe { evento.GetType() }.map_err(texto)?;
        if tipo == METransformNeedInput.0 as u32 {
            let Ok(entrada) = fila.recv() else {
                return Ok(()); // captura parou
            };
            let amostra = amostra_da_textura(&entrada, duracao)?;
            if let Some(nova) = painel.bitrate_novo(bitrate, ideal)
                && let Some(api) = &api
            {
                bitrate = nova;
                // SAFETY: valor local; os encoders de hardware aceitam mudar a taxa em uso (os
                // que não aceitam só devolvem erro, e a taxa fica como estava).
                if unsafe { api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variante_u32(nova)) }
                    .is_ok()
                {
                    painel.alterar(|e| e.bitrate_alvo = nova);
                }
            }
            if painel.quadro_chave_pedido()
                && let Some(api) = &api
            {
                // SAFETY: valor local; o encoder faz deste quadro um quadro-chave.
                let _ =
                    unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variante_u32(1)) };
            }
            // SAFETY: amostra válida com a textura NV12 do mesmo dispositivo do encoder.
            unsafe { transform.ProcessInput(0, &amostra, 0) }
                .map_err(|e| format!("o encoder recusou um quadro: {}", texto(e)))?;
        } else if tipo == METransformHaveOutput.0 as u32
            && let Some(pacote) = pegar_saida(transform, versao)?
        {
            painel.alterar(|e| {
                e.quadros += 1;
                e.bytes += pacote.dados.len() as u64;
                if pacote.chave {
                    e.quadros_chave += 1;
                }
            });
            destino(&pacote);
        }
    }
}

fn amostra_da_textura(entrada: &Entrada, duracao: i64) -> Resultado<IMFSample> {
    // SAFETY: embrulha a textura (que continua nossa) numa amostra do Media Foundation.
    unsafe {
        let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &entrada.textura, 0, false)
            .map_err(texto)?;
        if let Ok(buffer_2d) = buffer.cast::<IMF2DBuffer>()
            && let Ok(tamanho) = buffer_2d.GetContiguousLength()
        {
            let _ = buffer.SetCurrentLength(tamanho);
        }
        let amostra = MFCreateSample().map_err(texto)?;
        amostra.AddBuffer(&buffer).map_err(texto)?;
        amostra.SetSampleTime(entrada.tempo_100ns).map_err(texto)?;
        amostra.SetSampleDuration(duracao).map_err(texto)?;
        Ok(amostra)
    }
}

/// Retira um pacote do encoder. `None` quando o encoder só trocou o formato de saída.
fn pegar_saida(transform: &IMFTransform, versao: Versao) -> Resultado<Option<Pacote>> {
    // SAFETY: segue o contrato do ProcessOutput: um buffer de saída, com amostra nossa só se o
    // encoder não fornecer a dele; os campos ManuallyDrop são recuperados logo depois.
    unsafe {
        let info = transform.GetOutputStreamInfo(0).map_err(texto)?;
        let fornece = info.dwFlags
            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                as u32
            != 0;
        let nossa = if fornece {
            None
        } else {
            let amostra = MFCreateSample().map_err(texto)?;
            let buffer = MFCreateMemoryBuffer(info.cbSize.max(1 << 20)).map_err(texto)?;
            amostra.AddBuffer(&buffer).map_err(texto)?;
            Some(amostra)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(nossa),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        let resultado = transform.ProcessOutput(0, &mut buffers, &mut status);
        let amostra = ManuallyDrop::take(&mut buffers[0].pSample);
        drop(ManuallyDrop::take(&mut buffers[0].pEvents));

        if let Err(e) = resultado {
            if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                let tipo = transform.GetOutputAvailableType(0, 0).map_err(texto)?;
                transform.SetOutputType(0, &tipo, 0).map_err(texto)?;
                return Ok(None);
            }
            return Err(format!("erro ao tirar o vídeo do encoder: {}", texto(e)));
        }
        let Some(amostra) = amostra else {
            return Ok(None);
        };

        let buffer = amostra.ConvertToContiguousBuffer().map_err(texto)?;
        let mut ptr = std::ptr::null_mut();
        let mut tamanho = 0u32;
        buffer
            .Lock(&mut ptr, None, Some(&mut tamanho))
            .map_err(texto)?;
        let dados = std::slice::from_raw_parts(ptr, tamanho as usize).to_vec();
        let _ = buffer.Unlock();

        let chave = amostra
            .GetUINT32(&MFSampleExtension_CleanPoint)
            .unwrap_or(0)
            != 0;
        let tempo_100ns = amostra.GetSampleTime().unwrap_or(0);
        Ok(Some(Pacote {
            versao,
            dados,
            tempo_100ns,
            chave,
        }))
    }
}

// ---------------------------------------------------------------- gravador .mp4

pub struct GravadorSistema {
    caminho: HSTRING,
    largura: u32,
    altura: u32,
    fps: u32,
    escritor: Option<(IMFSinkWriter, u32)>,
    inicio: i64,
    ultimo: i64,
}

// SAFETY: o sink writer do Media Foundation pode ser usado de qualquer thread, uma de cada vez;
// o gravador fica sempre atrás de um Mutex no app.
unsafe impl Send for GravadorSistema {}

impl GravadorSistema {
    pub fn novo(
        caminho: &Path,
        largura: u32,
        altura: u32,
        quadros_por_segundo: u32,
    ) -> Result<Self, ErroGravacao> {
        iniciar_media_foundation().map_err(ErroGravacao)?;
        Ok(Self {
            caminho: HSTRING::from(caminho.as_os_str()),
            largura,
            altura,
            fps: quadros_por_segundo.max(1),
            escritor: None,
            inicio: 0,
            ultimo: 0,
        })
    }

    fn abrir(&mut self, cabecalho: &[u8]) -> Resultado<()> {
        // SAFETY: cria o arquivo e o tipo H.264 com valores locais.
        unsafe {
            let mut atributos = None;
            MFCreateAttributes(&mut atributos, 1).map_err(texto)?;
            let atributos = atributos.ok_or("sem atributos")?;
            atributos
                .SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)
                .map_err(texto)?;
            let escritor =
                MFCreateSinkWriterFromURL(&self.caminho, None, &atributos).map_err(texto)?;
            let tipo = tipo_de_video(&MFVideoFormat_H264, self.largura, self.altura, self.fps)?;
            tipo.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, cabecalho)
                .map_err(texto)?;
            let fluxo = escritor.AddStream(&tipo).map_err(texto)?;
            escritor
                .SetInputMediaType(fluxo, &tipo, None)
                .map_err(texto)?;
            escritor.BeginWriting().map_err(texto)?;
            self.escritor = Some((escritor, fluxo));
        }
        Ok(())
    }

    pub fn escrever(&mut self, pacote: &Pacote) -> Result<(), ErroGravacao> {
        if self.escritor.is_none() {
            // Só começa num quadro-chave, que traz o cabeçalho (SPS e PPS).
            if !pacote.chave {
                return Ok(());
            }
            let Some(cabecalho) = cabecalho_h264(&pacote.dados) else {
                return Ok(());
            };
            self.abrir(&cabecalho)
                .map_err(|e| ErroGravacao(format!("não deu para criar o arquivo: {e}")))?;
            self.inicio = pacote.tempo_100ns;
        }
        let Some((escritor, fluxo)) = &self.escritor else {
            return Ok(());
        };
        let tempo = (pacote.tempo_100ns - self.inicio).max(self.ultimo);
        self.ultimo = tempo;
        let duracao = 10_000_000 / i64::from(self.fps);
        // SAFETY: copia os bytes do pacote para um buffer nosso, dentro do tamanho alocado.
        let r: Resultado<()> = unsafe {
            (|| {
                let buffer = MFCreateMemoryBuffer(pacote.dados.len() as u32).map_err(texto)?;
                let mut ptr = std::ptr::null_mut();
                buffer.Lock(&mut ptr, None, None).map_err(texto)?;
                std::ptr::copy_nonoverlapping(pacote.dados.as_ptr(), ptr, pacote.dados.len());
                buffer.Unlock().map_err(texto)?;
                buffer
                    .SetCurrentLength(pacote.dados.len() as u32)
                    .map_err(texto)?;
                let amostra = MFCreateSample().map_err(texto)?;
                amostra.AddBuffer(&buffer).map_err(texto)?;
                amostra.SetSampleTime(tempo).map_err(texto)?;
                amostra.SetSampleDuration(duracao).map_err(texto)?;
                if pacote.chave {
                    amostra
                        .SetUINT32(&MFSampleExtension_CleanPoint, 1)
                        .map_err(texto)?;
                }
                escritor.WriteSample(*fluxo, &amostra).map_err(texto)
            })()
        };
        r.map_err(|e| ErroGravacao(format!("erro ao gravar: {e}")))
    }

    pub fn segundos(&self) -> f64 {
        self.ultimo as f64 / 10_000_000.0
    }

    pub fn finalizar(self) -> Result<(), ErroGravacao> {
        let Some((escritor, _)) = self.escritor else {
            return Err(ErroGravacao(
                "nenhum quadro-chave chegou; nada foi gravado".into(),
            ));
        };
        // SAFETY: fecha o arquivo aberto por este gravador.
        unsafe { escritor.Finalize() }
            .map_err(|e| ErroGravacao(format!("erro ao fechar o arquivo: {}", texto(e))))
    }
}
