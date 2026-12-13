//! Tela inicial: as duas ações do app, Transmitir e Assistir.
//!
//! Transmitir abre a escolha da fonte, a prévia ao vivo e a transmissão; Assistir entra numa
//! transmissão pelo convite. Configurações escolhe o modo de encontro e mostra a identidade.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use stream_core::{VERSION, resumo_do_sistema};

use crate::assistir::Assistir;
use crate::configuracoes::Configuracoes;
use crate::perfil::Perfil;
use crate::transmitir::{self, Transmitir};

pub struct TelaInicial {
    sistema: String,
    perfil: Rc<RefCell<Perfil>>,
    /// Aberta quando o usuário clica em Configurações.
    configuracoes: Option<Configuracoes>,
    /// Aberta quando o usuário clica em Transmitir.
    transmitir: Option<Transmitir>,
    /// Aberta quando o usuário clica em Assistir.
    assistir: Option<Assistir>,
}

impl TelaInicial {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        esconder_janela_da_captura(cc);
        Self {
            sistema: resumo_do_sistema(),
            perfil: Rc::new(RefCell::new(Perfil::carregar())),
            configuracoes: None,
            transmitir: None,
            assistir: None,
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
        if let Some(tela) = &mut self.configuracoes {
            match tela.ui(ui) {
                transmitir::Acao::Nenhuma => {}
                transmitir::Acao::Voltar => self.configuracoes = None,
            }
            return;
        }
        if let Some(tela) = &mut self.assistir {
            match tela.ui(ui) {
                transmitir::Acao::Nenhuma => {}
                transmitir::Acao::Voltar => self.assistir = None,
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
                    self.transmitir = Some(Transmitir::new(Rc::clone(&self.perfil)));
                }
                ui.add_space(8.0);
                if ui
                    .add_sized(tamanho, egui::Button::new("Assistir"))
                    .on_hover_text("Entrar numa transmissão com o convite dela.")
                    .clicked()
                {
                    self.assistir = Some(Assistir::new(Rc::clone(&self.perfil)));
                }
                ui.add_space(8.0);
                if ui
                    .add_sized(tamanho, egui::Button::new("Configurações"))
                    .on_hover_text("Seu nome, sua identidade e o modo de encontro.")
                    .clicked()
                {
                    self.configuracoes = Some(Configuracoes::new(Rc::clone(&self.perfil)));
                }
                ui.add_space(14.0);
                let perfil = self.perfil.borrow();
                ui.weak(format!(
                    "Você: {} · identidade {} · encontro: {}",
                    perfil.configuracoes.nome,
                    perfil.identidade.resumo(),
                    perfil.configuracoes.descricao_do_modo()
                ));
            });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.weak(format!("versão {VERSION} · {}", self.sistema));
            });
        });
    }
}
