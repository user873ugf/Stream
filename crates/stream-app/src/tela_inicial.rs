//! Tela inicial: as duas ações do app, Transmitir e Assistir.
//!
//! Transmitir abre a escolha da fonte, a prévia ao vivo e a transmissão; Assistir entra numa
//! transmissão pelo convite. Configurações escolhe o modo de encontro e mostra a identidade.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use stream_capture::JanelaNaCaptura;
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
    /// Janela do app (no Windows, o `HWND`; no macOS, o `NSView`), para escondê-la da captura.
    janela: Option<isize>,
    /// Última escolha de esconder da captura aplicada na janela, e o resultado.
    esconder_aplicado: Option<bool>,
    janela_na_captura: Option<Result<JanelaNaCaptura, String>>,
}

impl TelaInicial {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        Self {
            sistema: resumo_do_sistema(),
            perfil: Rc::new(RefCell::new(Perfil::carregar())),
            configuracoes: None,
            transmitir: None,
            assistir: None,
            janela: janela_nativa(cc),
            esconder_aplicado: None,
            janela_na_captura: None,
        }
    }

    /// Aplica a opção "Esconder o Stream da captura de tela" quando ela muda (e ao abrir).
    /// O app tem uma janela só (o PiP e os menus são a mesma janela), então basta ela.
    fn aplicar_esconder_da_captura(&mut self) {
        let esconder = self.perfil.borrow().configuracoes.esconder_da_captura;
        if self.esconder_aplicado == Some(esconder) {
            return;
        }
        self.esconder_aplicado = Some(esconder);
        if let Some(janela) = self.janela {
            self.janela_na_captura = Some(
                stream_capture::esconder_da_captura(janela, esconder).map_err(|e| e.to_string()),
            );
        }
    }
}

/// Identificador nativo da janela principal: o `HWND` no Windows, o `NSView` no macOS.
fn janela_nativa(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view.as_ptr() as isize),
        _ => None,
    }
}

impl eframe::App for TelaInicial {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.aplicar_esconder_da_captura();
        if let Some(tela) = &mut self.transmitir {
            match tela.ui(ui) {
                transmitir::Acao::Nenhuma => {}
                transmitir::Acao::Voltar => self.transmitir = None,
            }
            return;
        }
        if let Some(tela) = &mut self.configuracoes {
            tela.janela_na_captura = self.janela_na_captura.clone();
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
