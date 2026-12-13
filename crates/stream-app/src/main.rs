//! Ponto de entrada do app: abre a janela principal.

// No Windows, em release, não abre o console preto junto com a janela.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assistir;
mod configuracoes;
mod perfil;
mod tela_inicial;
mod transmitir;

use eframe::egui;
use stream_core::APP_NAME;

fn main() -> eframe::Result {
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([360.0, 280.0]),
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        opcoes,
        Box::new(|cc| Ok(Box::new(tela_inicial::TelaInicial::new(cc)))),
    )
}
