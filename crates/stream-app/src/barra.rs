//! A barra da janela, desenhada pelo app e sempre da cor do fundo do tema.
//!
//! No macOS, os três botões coloridos continuam sendo os do sistema, por cima da nossa barra.

use eframe::egui::{
    self, Align, Layout, Rect, Sense, Ui, UiBuilder, Vec2, ViewportCommand, WidgetInfo, pos2, vec2,
};

use crate::textos::{T, t};
use crate::visual::icones::{self, Icone};
use crate::visual::{atual, cor};

pub const ALTURA: f32 = 40.0;
/// Espaço dos botões do sistema no macOS.
const BOTOES_DO_MAC: f32 = 80.0;

/// Desenha a barra no alto de `janela`. `conteudo` põe o que a tela quiser no meio (o aviso de
/// "Ao vivo"); o resto da barra arrasta a janela.
pub fn mostrar(ui: &mut Ui, janela: Rect, conteudo: impl FnOnce(&mut Ui)) {
    let area = janela.with_max_y(janela.top() + ALTURA);
    let ctx = ui.ctx().clone();
    let maximizada = ctx.input(|i| i.viewport().maximized == Some(true));
    let fundo = ui.interact(
        area,
        egui::Id::unique("barra da janela"),
        Sense::click_and_drag(),
    );
    if fundo.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximizada));
    } else if fundo.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let mut meio = area;
    if cfg!(target_os = "macos") {
        meio.min.x += BOTOES_DO_MAC;
    } else {
        let v = atual();
        let c = cor(v.e.titlebar.cor);
        let mut x = area.right();
        for (nome, icone, comando) in [
            (T::Fechar, Icone::Fechar, ViewportCommand::Close),
            (
                if maximizada {
                    T::Restaurar
                } else {
                    T::Maximizar
                },
                Icone::Retangulo,
                ViewportCommand::Maximized(!maximizada),
            ),
            (
                T::Minimizar,
                Icone::Minimizar,
                ViewportCommand::Minimized(true),
            ),
        ] {
            let lugar = Rect::from_min_max(pos2(x - 46.0, area.top()), pos2(x, area.bottom()));
            x -= 46.0;
            let resposta = ui.interact(lugar, egui::Id::unique(("janela", nome)), Sense::click());
            resposta.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, t(nome)));
            let fechar = icone == Icone::Fechar;
            let sobre = resposta.hovered() || resposta.has_focus();
            if sobre {
                let fundo = if fechar {
                    egui::Color32::from_rgb(0xe8, 0x11, 0x23)
                } else {
                    c.gamma_multiply(0.14)
                };
                ui.painter().rect_filled(lugar, 0, fundo);
            }
            icones::desenhar(
                ui.painter(),
                Rect::from_center_size(lugar.center(), Vec2::splat(14.0)),
                icone,
                if sobre && fechar {
                    egui::Color32::WHITE
                } else {
                    c
                },
            );
            if resposta.clicked() {
                ctx.send_viewport_cmd(comando);
            }
        }
        meio.max.x = x;
    }
    let mut filho = ui.new_child(
        UiBuilder::new()
            .id_salt("meio da barra")
            .max_rect(meio.shrink2(vec2(14.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    conteudo(&mut filho);
}
