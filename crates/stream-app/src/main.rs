//! Ponto de entrada do app: abre a janela principal.

// No Windows, em release, não abre o console preto junto com a janela.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assistir;
mod configuracoes;
mod perfil;
mod pip;
mod tela_inicial;
mod transmitir;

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

fn main() -> eframe::Result {
    anotar_erros();
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size(TAMANHO_INICIAL_DA_JANELA)
            .with_min_inner_size(TAMANHO_MINIMO_DA_JANELA),
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        opcoes,
        Box::new(|cc| Ok(Box::new(tela_inicial::TelaInicial::new(cc)))),
    )
}
