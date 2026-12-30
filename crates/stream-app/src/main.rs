//! Ponto de entrada do app: abre a janela principal.

// No Windows, em release, não abre o console preto junto com a janela.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod arquivos;
mod assistir;
mod barra;
mod botoes;
mod chave;
mod configuracoes;
mod cor_da_barra;
mod desenho;
mod editor;
mod erros;
mod icone_da_barra;
mod lista;
mod marca;
mod medidas;
mod overlays;
mod perfil;
mod pip;
mod sons;
mod temas;
mod textos;
mod transmissor;
mod transmitir;
mod visual;

use eframe::egui;
use stream_core::APP_NAME;

/// Tamanho da janela ao abrir o app, em pontos.
pub const TAMANHO_INICIAL_DA_JANELA: egui::Vec2 = egui::vec2(1100.0, 700.0);
/// Menor tamanho da janela normal, em pontos (o picture-in-picture deixa ficar menor).
pub const TAMANHO_MINIMO_DA_JANELA: egui::Vec2 = egui::vec2(360.0, 280.0);

/// Arquivo onde os erros graves (panics) ficam anotados, para a pessoa mandar quando o app cair.
pub const ARQUIVO_DE_ERROS: &str = "erros.log";

/// Anota cada panic (de qualquer thread) em `erros.log`, com a pilha de chamadas, antes do aviso
/// normal. No Windows em release o app não tem console: sem isso a mensagem se perde.
fn anotar_erros() {
    let padrao = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(pasta) = perfil::pasta() {
            let _ = std::fs::create_dir_all(&pasta);
            let caminho = pasta.join(ARQUIVO_DE_ERROS);
            // Não deixa o arquivo crescer sem limite.
            if std::fs::metadata(&caminho).is_ok_and(|m| m.len() > 1_000_000) {
                let _ = std::fs::remove_file(&caminho);
            }
            let segundos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let thread = std::thread::current();
            let texto = format!(
                "--- Stream {} ({} {}), momento {segundos} (segundos desde 1970), thread {}\n\
                 {info}\n{}\n",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                thread.name().unwrap_or("sem nome"),
                std::backtrace::Backtrace::force_capture(),
            );
            if let Ok(mut arquivo) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&caminho)
            {
                use std::io::Write as _;
                let _ = arquivo.write_all(texto.as_bytes());
            }
        }
        padrao(info);
    }));
}

/// O logo, para a barra de tarefas no X11. Nos outros fica vazio, para o eframe não pôr o ícone do
/// egui: no Windows quem põe o logo é o `App`; no macOS vem do pacote, e no Wayland, do
/// `stream.desktop`.
fn icone_da_janela() -> egui::IconData {
    #[cfg(target_os = "linux")]
    return egui::IconData {
        rgba: marca::logo(128, 0.0),
        width: 128,
        height: 128,
    };
    #[cfg(not(target_os = "linux"))]
    egui::IconData::default()
}

fn main() -> eframe::Result {
    anotar_erros();
    // Um tema ilegível nunca tranca a pessoa: com este argumento (ou Ctrl+Shift+T) o app abre
    // com o tema de fábrica.
    let tema_padrao = std::env::args().any(|a| a == "--tema-padrao");
    let janela = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("stream")
        .with_icon(icone_da_janela())
        .with_inner_size(TAMANHO_INICIAL_DA_JANELA)
        .with_min_inner_size(TAMANHO_MINIMO_DA_JANELA)
        // Os overlays são transparentes, e o egui decide isso pela janela principal. Ela mesma é
        // pintada inteira.
        .with_transparent(true);
    // A barra é do app. No macOS ela fica por baixo dos botões do sistema.
    let janela = if cfg!(target_os = "macos") {
        janela
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false)
    } else {
        janela.with_decorations(false)
    };
    eframe::run_native(
        APP_NAME,
        eframe::NativeOptions {
            viewport: janela,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(app::App::novo(cc, tema_padrao)))),
    )
}
