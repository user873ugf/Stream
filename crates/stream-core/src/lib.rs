//! Partes comuns do Stream que não dependem da interface.
//!
//! Por enquanto só identifica o app e o sistema. Os módulos de captura,
//! codificação e rede entram aqui (ou em crates próprios) nas próximas fases.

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

#[cfg(test)]
mod testes {
    use super::*;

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
