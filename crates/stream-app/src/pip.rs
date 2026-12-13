//! Picture-in-picture de quem assiste: a janela vira um vídeo pequeno, sem bordas e sempre por
//! cima, no canto inferior direito do monitor. Aqui ficam as contas de tamanho e posição e as
//! alças para redimensionar a janela sem bordas; a tela Assistir decide quando entrar e sair.

use eframe::egui::{self, CursorIcon, Pos2, Rect, Sense, Vec2, ViewportCommand, vec2};
use egui::viewport::ResizeDirection;

/// Menor tamanho da janela no picture-in-picture, em pontos.
pub const TAMANHO_MINIMO: Vec2 = vec2(240.0, 135.0);
/// Tamanho de partida: 480 × 270 pontos para vídeo 16:9 (o Windows aplica a escala do monitor).
const LADO_MAIOR: Vec2 = vec2(480.0, 270.0);
/// Distância das bordas da área útil do monitor.
const MARGEM: f32 = 16.0;
/// Espessura das alças de redimensionar nas bordas e tamanho das dos cantos.
const BORDA: f32 = 6.0;
const CANTO: f32 = 16.0;

/// Como a janela estava antes do picture-in-picture, para voltar igual.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JanelaAnterior {
    /// Posição (canto de fora) e tamanho interno da janela normal, se já se soube.
    pub normal: Option<(Pos2, Vec2)>,
    pub maximizada: bool,
    pub tela_cheia: bool,
}

/// Tamanho inicial da janela para um vídeo de `video` pixels (16:9 se ainda não se sabe):
/// cabe em 480 × 270 pontos mantendo a proporção, nunca menor que [`TAMANHO_MINIMO`].
pub fn tamanho_inicial(video: Option<Vec2>) -> Vec2 {
    let proporcao = video
        .filter(|v| v.x > 0.0 && v.y > 0.0)
        .map_or(16.0 / 9.0, |v| v.x / v.y);
    let tamanho = if proporcao >= LADO_MAIOR.x / LADO_MAIOR.y {
        vec2(LADO_MAIOR.x, LADO_MAIOR.x / proporcao)
    } else {
        vec2(LADO_MAIOR.y * proporcao, LADO_MAIOR.y)
    };
    tamanho.max(TAMANHO_MINIMO).round()
}

/// Canto superior esquerdo para uma janela de `tamanho` ficar no canto inferior direito de
/// `area` (a área útil do monitor, em pontos), com uma margem.
pub fn posicao_no_canto(area: Rect, tamanho: Vec2) -> Pos2 {
    (area.max - tamanho - Vec2::splat(MARGEM))
        .max(area.min)
        .round()
}

/// Alças invisíveis nas bordas e cantos de `janela` que começam a redimensionar a janela
/// sem bordas, com o cursor certo ao passar o mouse.
pub fn alcas_de_redimensionar(ui: &egui::Ui, janela: Rect) {
    let (min, max) = (janela.min, janela.max);
    let alcas = [
        (
            Rect::from_min_max(min, min + Vec2::splat(CANTO)),
            ResizeDirection::NorthWest,
            CursorIcon::ResizeNorthWest,
        ),
        (
            Rect::from_min_max(
                Pos2::new(max.x - CANTO, min.y),
                Pos2::new(max.x, min.y + CANTO),
            ),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNorthEast,
        ),
        (
            Rect::from_min_max(
                Pos2::new(min.x, max.y - CANTO),
                Pos2::new(min.x + CANTO, max.y),
            ),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeSouthWest,
        ),
        (
            Rect::from_min_max(max - Vec2::splat(CANTO), max),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeSouthEast,
        ),
        (
            Rect::from_min_max(min, Pos2::new(max.x, min.y + BORDA)),
            ResizeDirection::North,
            CursorIcon::ResizeNorth,
        ),
        (
            Rect::from_min_max(Pos2::new(min.x, max.y - BORDA), max),
            ResizeDirection::South,
            CursorIcon::ResizeSouth,
        ),
        (
            Rect::from_min_max(min, Pos2::new(min.x + BORDA, max.y)),
            ResizeDirection::West,
            CursorIcon::ResizeWest,
        ),
        (
            Rect::from_min_max(Pos2::new(max.x - BORDA, min.y), max),
            ResizeDirection::East,
            CursorIcon::ResizeEast,
        ),
    ];
    for (i, (area, direcao, cursor)) in alcas.into_iter().enumerate() {
        let resposta = ui.interact(area, egui::Id::unique(("pip_alca", i)), Sense::drag());
        if resposta.hovered() || resposta.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if resposta.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direcao));
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tamanho_mantem_a_proporcao_do_video() {
        assert_eq!(tamanho_inicial(None), vec2(480.0, 270.0));
        assert_eq!(
            tamanho_inicial(Some(vec2(3840.0, 2160.0))),
            vec2(480.0, 270.0)
        );
        // Ultrawide: mais baixo.
        assert_eq!(
            tamanho_inicial(Some(vec2(2560.0, 1080.0))),
            vec2(480.0, 203.0)
        );
        // 4:3: mais estreito.
        assert_eq!(
            tamanho_inicial(Some(vec2(1024.0, 768.0))),
            vec2(360.0, 270.0)
        );
        // Vídeo em pé não fica mais estreito que o mínimo.
        assert_eq!(
            tamanho_inicial(Some(vec2(1080.0, 1920.0))),
            vec2(240.0, 270.0)
        );
    }

    #[test]
    fn posicao_no_canto_inferior_direito() {
        let area = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(2560.0, 1400.0));
        assert_eq!(
            posicao_no_canto(area, vec2(480.0, 270.0)),
            Pos2::new(2064.0, 1114.0)
        );
        // Monitor à esquerda do principal (coordenadas negativas).
        let area = Rect::from_min_max(Pos2::new(-1920.0, 0.0), Pos2::new(0.0, 1040.0));
        assert_eq!(
            posicao_no_canto(area, vec2(480.0, 270.0)),
            Pos2::new(-496.0, 754.0)
        );
        // Nunca sai pela esquerda ou por cima.
        let area = Rect::from_min_max(Pos2::new(100.0, 50.0), Pos2::new(300.0, 200.0));
        assert_eq!(
            posicao_no_canto(area, vec2(480.0, 270.0)),
            Pos2::new(100.0, 50.0)
        );
    }
}
