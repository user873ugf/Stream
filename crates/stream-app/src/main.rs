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

fn main() -> eframe::Result {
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
