//! Decodificação no Windows com os decodificadores do Media Foundation.
//!
//! H.264 usa o decodificador que vem com o Windows. HEVC e AV1 usam o que estiver instalado
//! (as extensões "HEVC Video Extensions" e "AV1 Video Extension" da Microsoft Store, ou o do
//! fabricante da placa); se não houver, o codec fica fora da negociação.
//!
//! O decodificador da Microsoft (MFT síncrono) usa a placa de vídeo pelo DXVA quando recebe um
//! dispositivo Direct3D 11; as imagens saem como texturas NV12 na GPU, que copiamos para uma
//! textura de leitura. Sem placa compatível ele decodifica no processador e entrega a imagem
//! direto na memória. Nos dois casos a imagem NV12 vira RGBA em `nv12_para_rgba`.
//!
//! Tudo roda na thread do decodificador (criada em lib.rs). Todo `unsafe` aqui é chamada de
//! API do Windows; cada bloco diz por que é seguro.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use ::windows::Win32::Foundation::HMODULE;
use ::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use ::windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use ::windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFActivate,
    IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform,
    MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_LOW_LATENCY, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE,
    MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MF_VERSION, MFCreateDXGIDeviceManager, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_LITE, MFStartup,
    MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_LOCALMFT, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12,
};
use ::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use ::windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL};
use ::windows::core::{GUID, Interface, PWSTR};

use crate::{CodecDeVideo, QuadroDecodificado, nv12_para_rgba};

fn subtipo(codec: CodecDeVideo) -> GUID {
    match codec {
        CodecDeVideo::Av1 => MFVideoFormat_AV1,
        CodecDeVideo::H265 => MFVideoFormat_HEVC,
        CodecDeVideo::H264 => MFVideoFormat_H264,
    }
}

/// H.264 sempre (vem com o Windows); HEVC e AV1 se houver decodificador instalado.
pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    if iniciar_media_foundation().is_err() {
        return vec![CodecDeVideo::H264];
    }
    CodecDeVideo::PREFERENCIA
        .into_iter()
        .filter(|&c| {
            c == CodecDeVideo::H264 || decodificadores(c).is_ok_and(|lista| !lista.is_empty())
        })
        .collect()
}

/// Decodificadores síncronos registrados para o codec, que entregam NV12.
fn decodificadores(codec: CodecDeVideo) -> Resultado<Vec<IMFActivate>> {
    let entrada = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtipo(codec),
    };
    let saida = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut quantos = 0u32;
    // SAFETY: tipos locais; a lista é alocada pelo sistema e liberada abaixo.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&entrada),
            Some(&saida),
            &mut lista,
            &mut quantos,
        )
    }
    .map_err(texto)?;
    let mut ativadores = Vec::with_capacity(quantos as usize);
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

fn nome_do_ativador(ativador: &IMFActivate) -> Option<String> {
    let mut ptr = PWSTR::null();
    let mut tamanho = 0u32;
    // SAFETY: o sistema aloca o texto; copiamos e liberamos com CoTaskMemFree.
    unsafe {
        ativador
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut ptr, &mut tamanho)
            .ok()?;
        let texto = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0 as *const _));
        texto
    }
}

/// Abre o decodificador do codec. Devolve também o nome para mostrar.
fn criar_decodificador(codec: CodecDeVideo) -> Resultado<(IMFTransform, String)> {
    if codec == CodecDeVideo::H264 {
        // SAFETY: cria o decodificador H.264 que vem com o Windows.
        let transform =
            unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("o decodificador H.264 do Windows não abriu: {}", texto(e)))?;
        return Ok((transform, "Microsoft H.264".into()));
    }
    let mut ultimo_erro = format!(
        "nenhum decodificador {} instalado (instale a extensão de vídeo da Microsoft Store)",
        codec.nome()
    );
    for ativador in decodificadores(codec)? {
        let nome = nome_do_ativador(&ativador).unwrap_or_else(|| codec.nome().to_string());
        // SAFETY: cria o objeto descrito pelo ativador.
        match unsafe { ativador.ActivateObject::<IMFTransform>() } {
            Ok(t) => return Ok((t, nome)),
            Err(e) => ultimo_erro = format!("{nome}: {}", texto(e)),
        }
    }
    Err(ultimo_erro)
}

type Resultado<T> = Result<T, String>;

fn texto(e: ::windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0)
}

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

/// Formato da imagem que sai do decodificador.
#[derive(Clone, Copy, Default)]
struct Formato {
    /// Tamanho do quadro no buffer (pode ter linhas a mais, ex.: 1088 para um vídeo de 1080).
    largura: u32,
    altura: u32,
    /// Parte visível.
    visivel: (u32, u32, u32, u32),
}

pub struct Motor {
    transform: IMFTransform,
    codec: CodecDeVideo,
    nome: String,
    /// Placa de vídeo, se o decodificador aceitou usá-la.
    placa: Option<Placa>,
    /// O decodificador entrega as próprias amostras (modo placa de vídeo).
    fornece_amostras: bool,
    formato: Formato,
    rgba: Vec<u8>,
}

struct Placa {
    contexto: ID3D11DeviceContext,
    device: ID3D11Device,
    /// Textura de leitura do tamanho da imagem decodificada (recriada se mudar).
    leitura: Option<(ID3D11Texture2D, u32, u32)>,
    _gerenciador: IMFDXGIDeviceManager,
}

impl Motor {
    pub fn abrir(codec: CodecDeVideo) -> Resultado<Self> {
        // SAFETY: liga o COM nesta thread (a do decodificador) no modo multithread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        iniciar_media_foundation()?;
        let (transform, nome) = criar_decodificador(codec)?;

        // SAFETY: atributos e opções do MFT recém-criado, com valores locais.
        unsafe {
            if let Ok(atributos) = transform.GetAttributes() {
                let _ = atributos.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            if let Ok(api) = transform.cast::<ICodecAPI>() {
                // Entrega cada imagem assim que ela fica pronta, sem segurar quadros.
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &variante_bool(true));
            }
        }
        let placa = ligar_placa(&transform).ok();

        let mut motor = Self {
            transform,
            codec,
            nome,
            placa,
            fornece_amostras: false,
            formato: Formato::default(),
            rgba: Vec::new(),
        };
        motor.configurar_tipos()?;
        // SAFETY: mensagens de início de fluxo, sem ponteiros.
        unsafe {
            let t = &motor.transform;
            t.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .map_err(texto)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(texto)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(texto)?;
        }
        Ok(motor)
    }

    pub fn nome(&self) -> String {
        if self.placa.is_some() {
            format!("{} (na placa de vídeo)", self.nome)
        } else {
            format!("{} (no processador)", self.nome)
        }
    }

    pub fn na_placa(&self) -> bool {
        self.placa.is_some()
    }

    fn configurar_tipos(&mut self) -> Resultado<()> {
        // SAFETY: cria o tipo de entrada com valores locais e o entrega ao MFT.
        unsafe {
            let entrada = MFCreateMediaType().map_err(texto)?;
            entrada
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(texto)?;
            entrada
                .SetGUID(&MF_MT_SUBTYPE, &subtipo(self.codec))
                .map_err(texto)?;
            self.transform.SetInputType(0, &entrada, 0).map_err(|e| {
                format!(
                    "o decodificador recusou {}: {}",
                    self.codec.nome(),
                    texto(e)
                )
            })?;
        }
        self.escolher_saida()
    }

    /// Escolhe NV12 entre os formatos de saída oferecidos e lê o tamanho da imagem.
    fn escolher_saida(&mut self) -> Resultado<()> {
        let mut indice = 0;
        loop {
            // SAFETY: só consulta o tipo de índice `indice`; o fim da lista vem como erro.
            let tipo = unsafe { self.transform.GetOutputAvailableType(0, indice) }
                .map_err(|e| format!("o decodificador não oferece NV12: {}", texto(e)))?;
            // SAFETY: lê um atributo do tipo devolvido.
            let subtipo = unsafe { tipo.GetGUID(&MF_MT_SUBTYPE) }.unwrap_or(GUID::zeroed());
            if subtipo == MFVideoFormat_NV12 {
                // SAFETY: entrega ao MFT um tipo que ele mesmo ofereceu.
                unsafe { self.transform.SetOutputType(0, &tipo, 0) }.map_err(texto)?;
                self.formato = ler_formato(&tipo);
                // SAFETY: consulta as características da saída.
                let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(texto)?;
                self.fornece_amostras = info.dwFlags
                    & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
                        | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32
                    != 0;
                return Ok(());
            }
            indice += 1;
        }
    }

    pub fn decodificar(
        &mut self,
        dados: &[u8],
        tempo_100ns: i64,
        saida: &mut dyn FnMut(QuadroDecodificado),
    ) -> Resultado<()> {
        let amostra = amostra_de_bytes(dados, tempo_100ns)?;
        loop {
            // SAFETY: amostra válida, nossa.
            match unsafe { self.transform.ProcessInput(0, &amostra, 0) } {
                Ok(()) => break,
                // Ainda tem imagem para sair: tira e tenta de novo.
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    if !self.tirar_imagens(saida)? {
                        return Err("o decodificador travou".into());
                    }
                }
                Err(e) => return Err(format!("o decodificador recusou um quadro: {}", texto(e))),
            }
        }
        self.tirar_imagens(saida)?;
        Ok(())
    }

    /// Tira todas as imagens prontas. Devolve se saiu alguma.
    fn tirar_imagens(&mut self, saida: &mut dyn FnMut(QuadroDecodificado)) -> Resultado<bool> {
        let mut alguma = false;
        loop {
            match self.tirar_uma()? {
                Saida::Imagem(q) => {
                    alguma = true;
                    saida(q);
                }
                Saida::FormatoMudou => alguma = true,
                Saida::Nada => return Ok(alguma),
            }
        }
    }

    fn tirar_uma(&mut self) -> Resultado<Saida> {
        let nossa = if self.fornece_amostras {
            None
        } else {
            // SAFETY: consulta o tamanho pedido e cria uma amostra com um buffer desse tamanho.
            unsafe {
                let info = self.transform.GetOutputStreamInfo(0).map_err(texto)?;
                let amostra = MFCreateSample().map_err(texto)?;
                let buffer = MFCreateMemoryBuffer(info.cbSize.max(1)).map_err(texto)?;
                amostra.AddBuffer(&buffer).map_err(texto)?;
                Some(amostra)
            }
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(nossa),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        // SAFETY: um buffer de saída, como o MFT pede; os campos ManuallyDrop são recuperados
        // logo em seguida, uma única vez.
        let resultado = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
        // SAFETY: cada campo é retirado uma única vez.
        let amostra = unsafe { ManuallyDrop::take(&mut buffers[0].pSample) };
        // SAFETY: idem.
        drop(unsafe { ManuallyDrop::take(&mut buffers[0].pEvents) });

        match resultado {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(Saida::Nada),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // Tamanho novo (ex.: quem transmite trocou a resolução).
                self.escolher_saida()?;
                return Ok(Saida::FormatoMudou);
            }
            Err(e) => return Err(format!("erro ao tirar a imagem: {}", texto(e))),
        }
        let Some(amostra) = amostra else {
            return Ok(Saida::Nada);
        };
        self.converter(&amostra).map(Saida::Imagem)
    }

    fn converter(&mut self, amostra: &IMFSample) -> Resultado<QuadroDecodificado> {
        // SAFETY: a amostra tem pelo menos um buffer.
        let buffer = unsafe { amostra.GetBufferByIndex(0) }.map_err(texto)?;
        let (_, _, largura, altura) = self.formato.visivel;
        if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>()
            && let Some(placa) = &mut self.placa
        {
            placa.ler_textura(&dxgi, self.formato.visivel, &mut self.rgba)?;
        } else {
            ler_memoria(&buffer, self.formato, &mut self.rgba)?;
        }
        Ok(QuadroDecodificado {
            largura,
            altura,
            rgba: std::mem::take(&mut self.rgba),
        })
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        // SAFETY: avisa o fim; erros aqui não importam mais.
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}

enum Saida {
    Imagem(QuadroDecodificado),
    FormatoMudou,
    Nada,
}

impl Placa {
    /// Copia a textura NV12 decodificada para a textura de leitura e converte para RGBA.
    fn ler_textura(
        &mut self,
        dxgi: &IMFDXGIBuffer,
        visivel: (u32, u32, u32, u32),
        rgba: &mut Vec<u8>,
    ) -> Resultado<()> {
        let mut textura: Option<ID3D11Texture2D> = None;
        // SAFETY: pede a textura com o IID certo; a saída é uma Option local do mesmo tipo.
        unsafe {
            dxgi.GetResource(
                &ID3D11Texture2D::IID,
                &mut textura as *mut Option<ID3D11Texture2D> as *mut *mut core::ffi::c_void,
            )
        }
        .map_err(texto)?;
        let textura = textura.ok_or("a imagem decodificada não tem textura")?;
        // SAFETY: só consulta o índice da fatia.
        let fatia = unsafe { dxgi.GetSubresourceIndex() }.map_err(texto)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: destino válido.
        unsafe { textura.GetDesc(&mut desc) };

        if self
            .leitura
            .as_ref()
            .is_none_or(|(_, l, a)| (*l, *a) != (desc.Width, desc.Height))
        {
            let desc_leitura = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut nova = None;
            // SAFETY: descrição válida, sem dados iniciais; saída numa Option local.
            unsafe {
                self.device
                    .CreateTexture2D(&desc_leitura, None, Some(&mut nova))
            }
            .map_err(texto)?;
            let nova = nova.ok_or("o Direct3D 11 não criou a textura de leitura")?;
            self.leitura = Some((nova, desc.Width, desc.Height));
        }
        let Some((leitura, _, altura_textura)) = &self.leitura else {
            return Err("sem textura de leitura".into());
        };

        // SAFETY: copia a fatia inteira para a nossa textura do mesmo tamanho e formato e a
        // lê (esperando a GPU: esta thread é só do decodificador).
        unsafe {
            self.contexto
                .CopySubresourceRegion(leitura, 0, 0, 0, 0, &textura, fatia, None);
            let mut mapa = D3D11_MAPPED_SUBRESOURCE::default();
            self.contexto
                .Map(leitura, 0, D3D11_MAP_READ, 0, Some(&mut mapa))
                .map_err(texto)?;
            let passo = mapa.RowPitch as usize;
            let altura_total = *altura_textura as usize;
            let base = mapa.pData as *const u8;
            let y = std::slice::from_raw_parts(base, passo * altura_total);
            let uv = std::slice::from_raw_parts(
                base.add(passo * altura_total),
                passo * altura_total / 2,
            );
            converter_visivel(y, uv, passo, visivel, rgba);
            self.contexto.Unmap(leitura, 0);
        }
        Ok(())
    }
}

/// Converte só a parte visível (a imagem pode ter linhas e colunas sobrando no fim).
fn converter_visivel(
    y: &[u8],
    uv: &[u8],
    passo: usize,
    visivel: (u32, u32, u32, u32),
    rgba: &mut Vec<u8>,
) {
    let (x0, y0, largura, altura) = (
        visivel.0 as usize & !1,
        visivel.1 as usize & !1,
        visivel.2 as usize,
        visivel.3 as usize,
    );
    let y = &y[y0 * passo + x0..];
    let uv = &uv[(y0 / 2) * passo + x0..];
    nv12_para_rgba(y, uv, passo, largura, altura, rgba);
}

/// Imagem decodificada no processador: está na memória, NV12 com o passo do buffer.
fn ler_memoria(buffer: &IMFMediaBuffer, formato: Formato, rgba: &mut Vec<u8>) -> Resultado<()> {
    let altura_total = formato.altura as usize;
    if let Ok(buffer_2d) = buffer.cast::<IMF2DBuffer>() {
        let mut inicio = std::ptr::null_mut();
        let mut passo = 0i32;
        // SAFETY: trava o buffer, lê dentro do tamanho de uma imagem NV12 com esse passo e
        // destrava.
        unsafe {
            buffer_2d.Lock2D(&mut inicio, &mut passo).map_err(texto)?;
            let passo = passo.unsigned_abs() as usize;
            let y = std::slice::from_raw_parts(inicio, passo * altura_total);
            let uv = std::slice::from_raw_parts(
                inicio.add(passo * altura_total),
                passo * altura_total / 2,
            );
            converter_visivel(y, uv, passo, formato.visivel, rgba);
            let _ = buffer_2d.Unlock2D();
        }
        return Ok(());
    }
    let mut inicio = std::ptr::null_mut();
    let mut tamanho = 0u32;
    // SAFETY: trava o buffer contíguo e lê dentro do tamanho informado.
    unsafe {
        buffer
            .Lock(&mut inicio, None, Some(&mut tamanho))
            .map_err(texto)?;
        let passo = formato.largura as usize;
        let necessario = passo * altura_total * 3 / 2;
        if (tamanho as usize) < necessario {
            let _ = buffer.Unlock();
            return Err("imagem decodificada menor que o esperado".into());
        }
        let y = std::slice::from_raw_parts(inicio, passo * altura_total);
        let uv =
            std::slice::from_raw_parts(inicio.add(passo * altura_total), passo * altura_total / 2);
        converter_visivel(y, uv, passo, formato.visivel, rgba);
        let _ = buffer.Unlock();
    }
    Ok(())
}

/// Tamanho do quadro e a parte visível (a "abertura mínima", se o vídeo informar).
fn ler_formato(tipo: &IMFMediaType) -> Formato {
    // SAFETY: lê atributos do tipo; o blob vai para um vetor local do tamanho certo.
    unsafe {
        let tamanho = tipo.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        let (largura, altura) = ((tamanho >> 32) as u32, tamanho as u32);
        let mut area = [0u8; 16];
        let mut lidos = 0u32;
        let visivel = if tipo
            .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, Some(&mut lidos))
            .is_ok()
            && lidos as usize >= area.len()
        {
            // MFVideoArea: OffsetX {fract: u16, value: i16}, OffsetY {..}, Area {cx: i32, cy: i32}.
            let x = i16::from_le_bytes([area[2], area[3]]).max(0) as u32;
            let y = i16::from_le_bytes([area[6], area[7]]).max(0) as u32;
            let cx = i32::from_le_bytes([area[8], area[9], area[10], area[11]]).max(0) as u32;
            let cy = i32::from_le_bytes([area[12], area[13], area[14], area[15]]).max(0) as u32;
            if cx > 0 && cy > 0 && x + cx <= largura && y + cy <= altura {
                (x, y, cx, cy)
            } else {
                (0, 0, largura, altura)
            }
        } else {
            (0, 0, largura, altura)
        };
        Formato {
            largura,
            altura,
            visivel,
        }
    }
}

/// Cria um dispositivo Direct3D 11 com suporte a vídeo e o entrega ao decodificador.
fn ligar_placa(transform: &IMFTransform) -> Resultado<Placa> {
    // SAFETY: consulta um atributo do MFT.
    let aceita = unsafe { transform.GetAttributes() }
        .and_then(|a| {
            // SAFETY: idem.
            unsafe { a.GetUINT32(&MF_SA_D3D11_AWARE) }
        })
        .unwrap_or(0)
        != 0;
    if !aceita {
        return Err("o decodificador não usa Direct3D 11".into());
    }
    let mut device = None;
    let mut contexto = None;
    // SAFETY: ponteiros de saída apontam para Options locais.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut contexto),
        )
    }
    .map_err(texto)?;
    let (device, contexto): (ID3D11Device, ID3D11DeviceContext) = match (device, contexto) {
        (Some(d), Some(c)) => (d, c),
        _ => return Err("o Direct3D 11 não criou o dispositivo".into()),
    };
    // O decodificador usa o dispositivo de outra thread: liga a proteção multithread.
    if let Ok(multi) = device.cast::<ID3D11Multithread>() {
        // SAFETY: só liga a proteção.
        let _ = unsafe { multi.SetMultithreadProtected(true) };
    }
    let mut token = 0u32;
    let mut gerenciador = None;
    // SAFETY: saídas em variáveis locais.
    unsafe { MFCreateDXGIDeviceManager(&mut token, &mut gerenciador) }.map_err(texto)?;
    let gerenciador: IMFDXGIDeviceManager = gerenciador.ok_or("sem gerenciador")?;
    // SAFETY: entrega o dispositivo válido com o token recebido acima, e o gerenciador ao MFT
    // (que guarda a própria referência).
    unsafe {
        gerenciador.ResetDevice(&device, token).map_err(texto)?;
        transform
            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gerenciador.as_raw() as usize)
            .map_err(texto)?;
    }
    Ok(Placa {
        contexto,
        device,
        leitura: None,
        _gerenciador: gerenciador,
    })
}

fn amostra_de_bytes(dados: &[u8], tempo_100ns: i64) -> Resultado<IMFSample> {
    // SAFETY: copia os bytes para um buffer nosso, dentro do tamanho alocado.
    unsafe {
        let buffer = MFCreateMemoryBuffer(dados.len().max(1) as u32).map_err(texto)?;
        let mut ptr = std::ptr::null_mut();
        buffer.Lock(&mut ptr, None, None).map_err(texto)?;
        std::ptr::copy_nonoverlapping(dados.as_ptr(), ptr, dados.len());
        buffer.Unlock().map_err(texto)?;
        buffer.SetCurrentLength(dados.len() as u32).map_err(texto)?;
        let amostra = MFCreateSample().map_err(texto)?;
        amostra.AddBuffer(&buffer).map_err(texto)?;
        amostra.SetSampleTime(tempo_100ns).map_err(texto)?;
        amostra.SetSampleDuration(166_667).map_err(texto)?;
        Ok(amostra)
    }
}

fn variante_bool(valor: bool) -> VARIANT {
    use ::windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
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
