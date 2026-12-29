//! Peças das telas: botões, interruptores, escolhas, textos. Todas seguem o visual em uso.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Galley, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, epaint::Shadow, pos2, vec2,
};
use std::sync::Arc;
use stream_tema::{EstiloDeIcone, Fonte, OndeIcone, PosicaoDoIcone};

use super::icones::{self, Icone};
use super::{atual, caixa, cor, formas_da_caixa, trabalho};

/// Altura comum dos botões, em pontos.
pub const ALTURA: f32 = 36.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cara {
    /// Com o fundo e a borda do tema.
    Normal,
    /// O botão principal da tela.
    Primario,
    /// Encerrar, remover.
    Perigo,
    /// Sem fundo até o mouse passar.
    Leve,
}

#[must_use]
pub struct Botao<'a> {
    texto: &'a str,
    icone: Option<Icone>,
    cara: Cara,
    selecionado: bool,
    ativo: bool,
    minimo: Vec2,
    escala: f32,
    dica: Option<&'a str>,
    /// Segue o estilo dos ícones do tema (os da tela inicial), em vez do traço simples do app.
    icone_do_tema: bool,
    a_esquerda: bool,
}

impl<'a> Botao<'a> {
    pub fn novo(texto: &'a str) -> Self {
        Self {
            texto,
            icone: None,
            cara: Cara::Normal,
            selecionado: false,
            ativo: true,
            minimo: vec2(0.0, ALTURA),
            escala: 1.0,
            dica: None,
            icone_do_tema: false,
            a_esquerda: false,
        }
    }

    /// Só o ícone; o texto vira a dica e o nome para leitores de tela.
    pub fn icone(icone: Icone, nome: &'a str) -> Self {
        Self {
            icone: Some(icone),
            dica: Some(nome),
            minimo: Vec2::splat(ALTURA),
            ..Self::novo("")
        }
    }

    pub fn com_icone(mut self, icone: impl Into<Option<Icone>>) -> Self {
        self.icone = icone.into();
        self
    }

    pub fn cara(mut self, cara: Cara) -> Self {
        self.cara = cara;
        self
    }

    pub fn selecionado(mut self, sim: bool) -> Self {
        self.selecionado = sim;
        self
    }

    pub fn ativo(mut self, sim: bool) -> Self {
        self.ativo = sim;
        self
    }

    pub fn minimo(mut self, tamanho: Vec2) -> Self {
        self.minimo = tamanho;
        self
    }

    pub fn escala(mut self, escala: f32) -> Self {
        self.escala = escala;
        self
    }

    pub fn dica(mut self, dica: &'a str) -> Self {
        self.dica = (!dica.is_empty()).then_some(dica);
        self
    }

    pub fn icone_do_tema(mut self) -> Self {
        self.icone_do_tema = true;
        self
    }

    pub fn a_esquerda(mut self) -> Self {
        self.a_esquerda = true;
        self
    }

    pub fn mostrar(self, ui: &mut Ui) -> Response {
        let v = atual();
        let fonte = &v.e.button.0;
        let e = self.escala;
        let cor_do_texto = match self.cara {
            Cara::Normal | Cara::Leve => cor(fonte.cor),
            Cara::Primario => cor(v.fundo()),
            Cara::Perigo => v.vivo(),
        };
        let cor_do_texto = if self.ativo {
            cor_do_texto
        } else {
            cor_do_texto.gamma_multiply(0.4)
        };
        let margem = if self.texto.is_empty() { 8.0 } else { 14.0 } * e;
        let galera =
            ui.painter()
                .layout_job(trabalho(self.texto, fonte, fonte.tamanho * e, cor_do_texto));
        let (lado, posicao, estilo) = if self.icone_do_tema {
            (v.e.icon.tamanho, v.e.icon.posicao, v.e.icon.estilo)
        } else {
            (17.0, PosicaoDoIcone::Antes, EstiloDeIcone::Linha)
        };
        let icone = self.icone.filter(|_| estilo != EstiloDeIcone::Nenhum);
        let lado = if icone.is_some() { lado * e } else { 0.0 };
        let folga = if icone.is_some() && !self.texto.is_empty() {
            8.0 * e
        } else {
            0.0
        };
        let em_pe = posicao == PosicaoDoIcone::EmCima;
        let conteudo = if em_pe {
            vec2(
                galera.size().x.max(lado),
                galera.size().y + lado + folga * 0.75,
            )
        } else {
            vec2(galera.size().x + lado + folga, galera.size().y.max(lado))
        };
        let tamanho = (conteudo + vec2(margem * 2.0, if em_pe { 20.0 * e } else { 8.0 }))
            .max(self.minimo * e);
        let sentido = if self.ativo {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (area, resposta) = ui.allocate_exact_size(tamanho, sentido);
        let nome = if self.texto.is_empty() {
            self.dica.unwrap_or_default()
        } else {
            self.texto
        };
        resposta.widget_info(|| WidgetInfo::labeled(egui::Role::Button, self.ativo, nome));
        if ui.is_rect_visible(area) {
            let p = ui.painter();
            let sobre = self.ativo && (resposta.hovered() || resposta.has_focus());
            let raio = v.e.button.1.borda.raio * e;
            let canto = CornerRadius::same(raio.min(area.height() / 2.0) as u8);
            match self.cara {
                Cara::Normal | Cara::Perigo => {
                    let mut c = v.e.button.1.clone();
                    c.borda.raio = raio;
                    if !self.ativo {
                        c.fundo.opacidade *= 0.5;
                    }
                    caixa(p, area, &c, &v);
                    if sobre || self.selecionado {
                        let mais = if self.selecionado { 0.14 } else { 0.08 };
                        p.rect_filled(area, canto, cor(fonte.cor).gamma_multiply(mais));
                    }
                }
                Cara::Primario => {
                    let c = v.texto();
                    let c = if sobre { c.gamma_multiply(0.88) } else { c };
                    p.rect_filled(
                        area,
                        canto,
                        if self.ativo { c } else { c.gamma_multiply(0.4) },
                    );
                }
                Cara::Leve => {
                    if self.selecionado {
                        p.rect_filled(area, canto, cor(v.botao()));
                    } else if sobre {
                        p.rect_filled(area, canto, cor(v.botao()).gamma_multiply(0.6));
                    }
                }
            }
            if resposta.has_focus() {
                p.rect_stroke(
                    area,
                    canto,
                    Stroke::new(1.5, v.texto()),
                    StrokeKind::Outside,
                );
            }
            let dentro = if self.a_esquerda {
                Rect::from_min_size(
                    pos2(area.left() + margem, area.center().y - conteudo.y / 2.0),
                    conteudo,
                )
            } else {
                Rect::from_center_size(area.center(), conteudo)
            };
            let (onde_icone, onde_texto) = if em_pe {
                (
                    pos2(dentro.center().x, dentro.top() + lado / 2.0),
                    pos2(
                        dentro.center().x - galera.size().x / 2.0,
                        dentro.bottom() - galera.size().y,
                    ),
                )
            } else {
                let texto_y = dentro.center().y - galera.size().y / 2.0;
                if posicao == PosicaoDoIcone::Depois {
                    (
                        pos2(dentro.right() - lado / 2.0, dentro.center().y),
                        pos2(dentro.left(), texto_y),
                    )
                } else {
                    (
                        pos2(dentro.left() + lado / 2.0, dentro.center().y),
                        pos2(dentro.left() + lado + folga, texto_y),
                    )
                }
            };
            if let Some(icone) = icone {
                let c = if self.icone_do_tema && self.cara == Cara::Normal {
                    cor(v.e.icon.cor)
                } else {
                    cor_do_texto
                };
                icones::com_estilo(
                    p,
                    Rect::from_center_size(onde_icone, Vec2::splat(lado)),
                    icone,
                    c,
                    estilo,
                );
            }
            p.galley(onde_texto, galera, cor_do_texto);
        }
        let resposta = if self.ativo {
            resposta.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resposta
        };
        match self.dica {
            Some(dica) => resposta.on_hover_text(dica),
            None => resposta,
        }
    }
}

pub fn botao(ui: &mut Ui, texto: &str) -> Response {
    Botao::novo(texto).mostrar(ui)
}

/// Texto com uma fonte do tema, quebrando linha.
pub fn letreiro(ui: &mut Ui, texto: &str, fonte: &Fonte, tamanho: f32, c: Color32) -> Response {
    ui.add(egui::Label::new(trabalho(texto, fonte, tamanho, c)).wrap())
}

/// Uma linha só, cortada com reticências; o texto inteiro aparece com o mouse em cima.
pub fn numa_linha(ui: &mut Ui, texto: &str, fonte: &Fonte, tamanho: f32, c: Color32) -> Response {
    ui.add(egui::Label::new(trabalho(texto, fonte, tamanho, c)).truncate())
}

pub fn titulo(ui: &mut Ui, texto: &str) -> Response {
    let v = atual();
    ui.horizontal(|ui| {
        if v.e.icon.aparece(OndeIcone::Titulos) {
            let lado = v.e.icon.tamanho;
            let (area, _) = ui.allocate_exact_size(Vec2::splat(lado), Sense::hover());
            icones::com_estilo(
                ui.painter(),
                area,
                v.e.icon.transmitir.into(),
                cor(v.e.icon.cor),
                v.e.icon.estilo,
            );
        }
        letreiro(ui, texto, &v.e.heading, v.e.heading.tamanho, v.texto())
    })
    .inner
}

pub fn subtitulo(ui: &mut Ui, texto: &str) -> Response {
    let v = atual();
    let mut fonte = v.e.heading.clone();
    fonte.peso = 600;
    letreiro(ui, texto, &fonte, v.e.text.tamanho + 1.0, v.texto())
}

pub fn texto(ui: &mut Ui, texto: &str) -> Response {
    let v = atual();
    letreiro(ui, texto, &v.e.text, v.e.text.tamanho, v.texto())
}

pub fn apoio(ui: &mut Ui, texto: &str) -> Response {
    let v = atual();
    letreiro(ui, texto, &v.e.text, v.e.text.tamanho, v.apagado())
}

pub fn alerta(ui: &mut Ui, texto: &str) -> Response {
    let v = atual();
    letreiro(ui, texto, &v.e.text, v.e.text.tamanho, v.alerta())
}

/// Fundo e borda do painel do tema em volta do conteúdo.
pub fn painel<R>(ui: &mut Ui, margem: f32, conteudo: impl FnOnce(&mut Ui) -> R) -> R {
    let v = atual();
    let fundo = ui.painter().add(egui::Shape::Noop);
    let saida = egui::Frame::new().inner_margin(margem).show(ui, conteudo);
    let area = saida.response.rect;
    let formas = formas_da_caixa(ui.ctx(), area, &v.e.panel, &v);
    ui.painter().set(fundo, egui::Shape::Vec(formas));
    saida.inner
}

/// Cartão sobre o painel (pedidos, avisos).
pub fn cartao<R>(ui: &mut Ui, borda: Option<Color32>, conteudo: impl FnOnce(&mut Ui) -> R) -> R {
    let v = atual();
    egui::Frame::new()
        .fill(cor(v.botao().misturar(v.painel(), 0.35)))
        .stroke(borda.map_or(Stroke::NONE, |c| Stroke::new(1.0, c)))
        .corner_radius(12)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            conteudo(ui)
        })
        .inner
}

/// Interruptor de ligar e desligar (44 × 26).
pub fn interruptor(ui: &mut Ui, ligado: &mut bool, nome: &str) -> Response {
    let v = atual();
    let (area, mut resposta) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::click());
    if resposta.clicked() {
        *ligado = !*ligado;
        resposta.mark_changed();
    }
    let valor = *ligado;
    resposta.widget_info(|| WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), valor, nome));
    let quanto = ui.ctx().animate_bool_responsive(resposta.id, valor);
    let apagado = v.botao().misturar(v.e.text.cor, 0.35);
    let trilho = apagado.misturar(v.e.heading.cor, quanto);
    let p = ui.painter();
    p.rect_filled(area, 13, cor(trilho));
    if resposta.has_focus() {
        p.rect_stroke(area, 13, Stroke::new(1.5, v.texto()), StrokeKind::Outside);
    }
    let x = egui::lerp(area.left() + 13.0..=area.right() - 13.0, quanto);
    p.circle_filled(pos2(x, area.center().y), 10.0, cor(v.painel()));
    resposta.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Linha de configuração: nome e explicação à esquerda, o controle à direita.
pub fn linha<R>(
    ui: &mut Ui,
    nome: &str,
    explicacao: &str,
    controle: impl FnOnce(&mut Ui) -> R,
) -> R {
    let largura = ui.available_width();
    // Em janela estreita, o controle vai para baixo.
    if largura < 420.0 {
        texto(ui, nome);
        if !explicacao.is_empty() {
            apoio(ui, explicacao);
        }
        let saida = ui.horizontal_wrapped(controle).inner;
        ui.add_space(8.0);
        return saida;
    }
    let saida = ui
        .horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.allocate_ui_with_layout(
                vec2(largura * 0.52, 0.0),
                egui::Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(largura * 0.52);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    texto(ui, nome);
                    if !explicacao.is_empty() {
                        apoio(ui, explicacao);
                    }
                },
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), controle)
                .inner
        })
        .inner;
    ui.add_space(10.0);
    saida
}

/// Várias opções lado a lado, uma marcada. Devolve `true` se mudou.
pub fn opcoes<V: PartialEq + Clone>(ui: &mut Ui, valor: &mut V, lista: &[(V, String)]) -> bool {
    let mut mudou = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for (opcao, nome) in lista {
            let marcada = valor == opcao;
            if Botao::novo(nome)
                .cara(if marcada {
                    Cara::Primario
                } else {
                    Cara::Normal
                })
                .minimo(vec2(0.0, 32.0))
                .mostrar(ui)
                .clicked()
                && !marcada
            {
                *valor = opcao.clone();
                mudou = true;
            }
        }
    });
    mudou
}

/// Controle deslizante com o valor escrito ao lado.
pub fn deslizador(
    ui: &mut Ui,
    valor: &mut f32,
    faixa: std::ops::RangeInclusive<f32>,
    passo: f64,
    sufixo: &str,
) -> Response {
    let v = atual();
    ui.horizontal(|ui| {
        let espaco = ui.available_width();
        ui.spacing_mut().slider_width = (espaco - 80.0).clamp(60.0, 220.0);
        let resposta = ui.add(
            egui::Slider::new(valor, faixa)
                .step_by(passo)
                .show_value(false),
        );
        let casas = usize::from(passo < 1.0);
        numa_linha(
            ui,
            &format!("{valor:.casas$}{sufixo}"),
            &v.e.text,
            v.e.text.tamanho,
            v.texto(),
        );
        resposta
    })
    .inner
}

/// Botão com duas linhas (o que é e o valor) que abre um menu.
pub fn seletor(
    ui: &mut Ui,
    legenda: &str,
    valor: &str,
    largura: f32,
    conteudo: impl FnOnce(&mut Ui),
) -> Response {
    let v = atual();
    let (area, resposta) = ui.allocate_exact_size(vec2(largura, 48.0), Sense::click());
    resposta.widget_info(|| {
        WidgetInfo::labeled(
            egui::Role::ComboBox,
            ui.is_enabled(),
            format!("{legenda}: {valor}"),
        )
    });
    let p = ui.painter();
    caixa(p, area, &v.e.button.1, &v);
    if resposta.hovered() || resposta.has_focus() {
        let raio = CornerRadius::same(v.e.button.1.borda.raio.min(24.0) as u8);
        p.rect_filled(area, raio, cor(v.e.button.0.cor).gamma_multiply(0.08));
    }
    let galera = |t: &str, tamanho: f32, c: Color32| -> Arc<Galley> {
        let mut job = trabalho(t, &v.e.button.0, tamanho, c);
        job.wrap = egui::text::TextWrapping::truncate_at_width(largura - 48.0);
        p.layout_job(job)
    };
    let c = cor(v.e.button.0.cor);
    let (em_cima, em_baixo) = (
        galera(legenda, 11.0, c.gamma_multiply(0.75)),
        galera(valor, v.e.button.0.tamanho.min(16.0), c),
    );
    let alto = em_cima.size().y + em_baixo.size().y;
    let topo = area.center().y - alto / 2.0;
    let x = area.left() + 14.0;
    let meio = topo + em_cima.size().y;
    p.galley(pos2(x, topo), em_cima, c);
    p.galley(pos2(x, meio), em_baixo, c);
    icones::desenhar(
        p,
        Rect::from_center_size(
            pos2(area.right() - 19.0, area.center().y),
            Vec2::splat(15.0),
        ),
        Icone::Baixo,
        c.gamma_multiply(0.75),
    );
    let resposta = resposta.on_hover_cursor(egui::CursorIcon::PointingHand);
    egui::Popup::menu(&resposta)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .show(|ui| {
            ui.set_min_width(largura - 16.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            conteudo(ui);
        });
    resposta
}

/// Linha clicável de um menu.
pub fn item(ui: &mut Ui, texto: &str, marcado: bool) -> Response {
    let largura = ui.available_width();
    Botao::novo(texto)
        .cara(Cara::Leve)
        .selecionado(marcado)
        .a_esquerda()
        .minimo(vec2(largura, 32.0))
        .mostrar(ui)
}

/// Janela por cima de tudo, com o resto escurecido. Devolve `true` se a pessoa clicou fora.
pub fn dialogo<R>(
    ctx: &egui::Context,
    nome: &str,
    largura: f32,
    conteudo: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let v = atual();
    let saida = egui::Modal::new(egui::Id::unique(nome))
        .backdrop_color(Color32::from_black_alpha(140))
        .frame(
            egui::Frame::new()
                .fill(cor(v.painel()))
                .stroke(Stroke::new(1.0, v.linha()))
                .corner_radius(16)
                .inner_margin(22)
                .shadow(Shadow {
                    offset: [0, 12],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(110),
                }),
        )
        .show(ctx, |ui| {
            ui.set_width(largura.min(ctx.content_rect().width() - 80.0));
            conteudo(ui)
        });
    let fora = saida.should_close();
    (saida.inner, fora)
}

/// Ícone solto, no fluxo da tela.
pub fn icone(ui: &mut Ui, icone: Icone, lado: f32, c: Color32) -> Response {
    let (area, resposta) = ui.allocate_exact_size(Vec2::splat(lado), Sense::hover());
    icones::desenhar(ui.painter(), area, icone, c);
    resposta
}
