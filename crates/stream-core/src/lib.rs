//! Partes comuns do Stream que não dependem da interface.
//!
//! Identifica o app e o sistema e define os codecs de vídeo que os outros crates
//! (codificação, decodificação e rede) negociam entre si.

/// Nome do app mostrado na janela e nos instaladores.
pub const APP_NAME: &str = "Stream";

/// Versão do app, lida do Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Sistema operacional em que o app está rodando.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
    Outro,
}

impl Os {
    /// Sistema atual, decidido na compilação.
    pub const fn atual() -> Self {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Outro
        }
    }

    /// Nome legível do sistema.
    pub const fn nome(self) -> &'static str {
        match self {
            Os::Windows => "Windows",
            Os::MacOs => "macOS",
            Os::Linux => "Linux",
            Os::Outro => "outro sistema",
        }
    }
}

/// Resumo de uma linha do ambiente, ex.: "Windows · x86_64".
pub fn resumo_do_sistema() -> String {
    format!("{} · {}", Os::atual().nome(), std::env::consts::ARCH)
}

/// Codec do vídeo transmitido. Os dois lados anunciam o que conseguem fazer e a conexão usa
/// o melhor que os dois têm em comum, nesta ordem: AV1, HEVC (H.265) e H.264.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CodecDeVideo {
    // A ordem das variantes é a ordem de preferência (a primeira é a melhor).
    Av1,
    H265,
    H264,
}

impl CodecDeVideo {
    /// Todos, do melhor para o pior.
    pub const PREFERENCIA: [CodecDeVideo; 3] =
        [CodecDeVideo::Av1, CodecDeVideo::H265, CodecDeVideo::H264];

    /// Nome para mostrar na tela.
    pub const fn nome(self) -> &'static str {
        match self {
            CodecDeVideo::Av1 => "AV1",
            CodecDeVideo::H265 => "HEVC (H.265)",
            CodecDeVideo::H264 => "H.264",
        }
    }

    /// O melhor codec que aparece nas duas listas (a ordem das listas não importa).
    pub fn melhor_em_comum(
        envio: &[CodecDeVideo],
        recebimento: &[CodecDeVideo],
    ) -> Option<CodecDeVideo> {
        Self::PREFERENCIA
            .into_iter()
            .find(|c| envio.contains(c) && recebimento.contains(c))
    }

    /// A lista sem repetições, do melhor para o pior.
    pub fn ordenar(codecs: &[CodecDeVideo]) -> Vec<CodecDeVideo> {
        Self::PREFERENCIA
            .into_iter()
            .filter(|c| codecs.contains(c))
            .collect()
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn escolhe_o_melhor_codec_em_comum() {
        use CodecDeVideo::*;
        assert_eq!(
            CodecDeVideo::melhor_em_comum(&[H264, H265, Av1], &[H264, Av1]),
            Some(Av1)
        );
        assert_eq!(
            CodecDeVideo::melhor_em_comum(&[H264, H265], &[H265, H264]),
            Some(H265)
        );
        assert_eq!(
            CodecDeVideo::melhor_em_comum(&[H264], &[Av1, H265, H264]),
            Some(H264)
        );
        assert_eq!(CodecDeVideo::melhor_em_comum(&[Av1], &[H264]), None);
        assert_eq!(CodecDeVideo::ordenar(&[H264, Av1, H264]), vec![Av1, H264]);
    }

    #[test]
    fn sistema_conhecido_nos_alvos_suportados() {
        if cfg!(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        )) {
            assert_ne!(Os::atual(), Os::Outro);
        }
    }

    #[test]
    fn resumo_tem_arquitetura() {
        assert!(resumo_do_sistema().contains(std::env::consts::ARCH));
    }
}
