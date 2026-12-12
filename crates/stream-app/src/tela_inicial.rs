//! Tela inicial: as duas ações do app, Transmitir e Entrar por link.
//!
//! Nesta fase os botões só mostram um aviso; as funções chegam nas próximas fases.

use eframe::egui;
use stream_core::{VERSION, resumo_do_sistema};

/// O que a tela está mostrando abaixo dos botões.
#[derive(Default)]
enum Aviso {
    #[default]
    Nenhum,
    Transmitir,
    Entrar,
}

pub struct TelaInicial {
    aviso: Aviso,
    sistema: String,
}

impl TelaInicial {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        Self {
            aviso: Aviso::Nenhum,
            sistema: resumo_do_sistema(),
        }
    }
}

impl eframe::App for TelaInicial {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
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
                    self.aviso = Aviso::Transmitir;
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
                    Aviso::Transmitir => {
                        ui.weak("Transmitir chega nas próximas fases.");
                    }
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
