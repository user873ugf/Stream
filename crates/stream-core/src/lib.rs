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

/// Resolução máxima do vídeo enviado. A imagem é reduzida para caber, mantendo a proporção.
///
/// A ordem das variantes é do menor para o maior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Resolucao {
    /// Só para quem assiste com internet fraca; quem transmite não escolhe esta.
    P480,
    P720,
    P1080,
    P1440,
    /// 4K: 3840 × 2160.
    P2160,
}

impl Resolucao {
    /// Todas, da menor para a maior.
    pub const TODAS: [Resolucao; 5] = [
        Resolucao::P480,
        Resolucao::P720,
        Resolucao::P1080,
        Resolucao::P1440,
        Resolucao::P2160,
    ];

    /// As que quem transmite pode escolher como máximo.
    pub const PARA_TRANSMITIR: [Resolucao; 4] = [
        Resolucao::P720,
        Resolucao::P1080,
        Resolucao::P1440,
        Resolucao::P2160,
    ];

    pub const fn nome(self) -> &'static str {
        match self {
            Resolucao::P480 => "480p",
            Resolucao::P720 => "720p",
            Resolucao::P1080 => "1080p",
            Resolucao::P1440 => "1440p",
            Resolucao::P2160 => "4K",
        }
    }

    /// Caixa (largura, altura) em que o vídeo tem que caber.
    pub const fn caixa(self) -> (u32, u32) {
        match self {
            Resolucao::P480 => (854, 480),
            Resolucao::P720 => (1280, 720),
            Resolucao::P1080 => (1920, 1080),
            Resolucao::P1440 => (2560, 1440),
            Resolucao::P2160 => (3840, 2160),
        }
    }

    /// Número de linhas: é ele que vai nas mensagens e nas configurações (720, 1080...).
    pub const fn linhas(self) -> u16 {
        self.caixa().1 as u16
    }

    pub fn de_linhas(linhas: u16) -> Option<Self> {
        Self::TODAS.into_iter().find(|r| r.linhas() == linhas)
    }

    /// O degrau logo abaixo.
    pub fn menor(self) -> Option<Self> {
        Self::TODAS.into_iter().rev().find(|r| *r < self)
    }

    /// O degrau logo acima.
    pub fn maior(self) -> Option<Self> {
        Self::TODAS.into_iter().find(|r| *r > self)
    }
}

/// Taxa de bits pedida ao encoder com a rede boa: cerca de 0,07 bit por pixel por quadro (boa
/// para tela, com texto nítido), entre 1 e 40 Mb/s.
pub fn bitrate_para(largura: u32, altura: u32, quadros_por_segundo: u32) -> u32 {
    let bits = u64::from(largura) * u64::from(altura) * u64::from(quadros_por_segundo) * 7 / 100;
    bits.clamp(1_000_000, 40_000_000) as u32
}

/// Uma versão do vídeo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Versao {
    pub codec: CodecDeVideo,
    pub resolucao: Resolucao,
}

/// Uma versão e como codificá-la agora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersaoEmUso {
    pub versao: Versao,
    pub bitrate: u32,
    pub quadros_por_segundo: u32,
}

/// Nome de um aplicativo para mostrar: sem caminho, ".exe" nem sobras, com maiúscula no começo
/// (`brave-browser` e `brave.exe` viram "Brave").
pub fn nome_amigavel(bruto: &str) -> String {
    let nome = bruto.trim().rsplit(['\\', '/']).next().unwrap_or("").trim();
    let termina = |s: &str, fim: &str| {
        s.len() > fim.len()
            && s.is_char_boundary(s.len() - fim.len())
            && s[s.len() - fim.len()..].eq_ignore_ascii_case(fim)
    };
    let mut nome = nome.to_string();
    for fim in [
        ".exe",
        ".app",
        ".bin",
        "-bin",
        "-stable",
        "-browser",
        " web browser",
        " browser",
    ] {
        if termina(&nome, fim) {
            nome.truncate(nome.len() - fim.len());
        }
    }
    // Identificadores como "org.gnome.Nautilus": vale a última parte.
    if !nome.contains(' ') && nome.matches('.').count() >= 2 {
        nome = nome.rsplit('.').next().unwrap_or("").to_string();
    }
    let nome = nome.replace(['_', '-'], " ");
    let nome = nome.trim();
    let mut letras = nome.chars();
    match letras.next() {
        Some(primeira) => primeira.to_uppercase().chain(letras).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn degraus_de_resolucao() {
        assert_eq!(Resolucao::P1080.menor(), Some(Resolucao::P720));
        assert_eq!(Resolucao::P480.menor(), None);
        assert_eq!(Resolucao::P2160.maior(), None);
        assert_eq!(Resolucao::de_linhas(1440), Some(Resolucao::P1440));
        assert_eq!(Resolucao::de_linhas(1), None);
    }

    #[test]
    fn bitrate_tem_limites() {
        assert_eq!(bitrate_para(1920, 1080, 60), 8_709_120);
        assert_eq!(bitrate_para(320, 240, 30), 1_000_000);
        assert_eq!(bitrate_para(7680, 4320, 60), 40_000_000);
    }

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

    #[test]
    fn nomes_de_aplicativo() {
        for (bruto, limpo) in [
            ("brave.exe", "Brave"),
            ("brave-browser", "Brave"),
            ("Brave Browser", "Brave"),
            ("C:\\Jogos\\meu_jogo.exe", "Meu jogo"),
            ("/usr/bin/firefox", "Firefox"),
            ("org.gnome.Nautilus", "Nautilus"),
            ("Google Chrome", "Google Chrome"),
            ("", ""),
            (".exe", ".exe"),
        ] {
            assert_eq!(nome_amigavel(bruto), limpo, "{bruto}");
        }
    }
}
