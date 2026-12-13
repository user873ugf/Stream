//! Tela inicial: as duas ações do app, Transmitir e Entrar por link.
//!
//! Transmitir abre a escolha da fonte com a prévia ao vivo; Entrar por link ainda só
//! mostra um aviso.

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use stream_core::{VERSION, resumo_do_sistema};

use crate::transmitir::{self, Transmitir};

/// O que a tela está mostrando abaixo dos botões.
#[derive(Default)]
enum Aviso {
    #[default]
    Nenhum,
    Entrar,
}

pub struct TelaInicial {
    aviso: Aviso,
    sistema: String,
    /// Aberta quando o usuário clica em Transmitir.
    transmitir: Option<Transmitir>,
}

impl TelaInicial {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        esconder_janela_da_captura(cc);
        Self {
            aviso: Aviso::Nenhum,
            sistema: resumo_do_sistema(),
            transmitir: None,
        }
    }
}

/// O app nunca aparece na própria captura: no lugar da janela dele fica um buraco.
/// Assim a prévia de um monitor não mostra a prévia dentro da prévia.
fn esconder_janela_da_captura(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        // Falha só em Windows antigos (antes do 10 versão 2004); nesse caso o app aparece.
        let _ = stream_capture::esconder_da_captura(win32.hwnd.get());
    }
}

impl eframe::App for TelaInicial {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(tela) = &mut self.transmitir {
            match tela.ui(ui) {
                transmitir::Acao::Nenhuma => {}
                transmitir::Acao::Voltar => self.transmitir = None,
            }
            return;
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.heading("Stream");
                ui.label("Transmita sua tela para até 3 amigos.");
                ui.add_space(28.0);

                let tamanho = egui::vec2(220.0, 40.0);
                if ui
                    .add_sized(tamanho, egui::Button::new("Transmitir"))
                    .clicked()
                {
                    self.aviso = Aviso::Nenhum;
                    self.transmitir = Some(Transmitir::new());
                }
                ui.add_space(8.0);
                if ui
                    .add_sized(tamanho, egui::Button::new("Entrar por link"))
                    .clicked()
                {
                    self.aviso = Aviso::Entrar;
                }

                ui.add_space(20.0);
                match self.aviso {
                    Aviso::Nenhum => {}
                    Aviso::Entrar => {
                        ui.weak("Entrar por link chega nas próximas fases.");
                    }
                }
            });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.weak(format!("versão {VERSION} · {}", self.sistema));
            });
        });
    }
}
