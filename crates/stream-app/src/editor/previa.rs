//! As prévias do editor: a parte que está mudando e uma janela inteira em miniatura, desenhadas
//! com as mesmas peças das telas de verdade. Clicar nelas não faz nada.

use std::rc::Rc;

use eframe::egui::{self, Align, Layout, Pos2, Rect, Sense, Ui, UiBuilder, Vec2, pos2, vec2};
use stream_tema::botoes::{Acao, Lugar};
use stream_tema::{Lado, OndeIcone, Parte, Tela};

use super::atras;
use crate::botoes::{self, Padrao};
use crate::textos::{T, t, tf};
use crate::visual::componentes::{self as c, Cara};
use crate::visual::icones::{self, Icone};
use crate::visual::{self, Visual, caixa, cor, so_borda, trabalho};

fn filho(ui: &mut Ui, nome: &str, area: Rect) -> Ui {
    let mut filho = ui.new_child(
        UiBuilder::new()
            .id_salt(nome)
            .max_rect(area)
            .layout(Layout::top_down(Align::Min)),
    );
    filho.set_clip_rect(area.expand(2.0).intersect(ui.clip_rect()));
    filho
}

/// Só o que está sendo mudado, em destaque.
pub fn parte(ui: &mut Ui, area: Rect, parte: Parte, v: &Rc<Visual>) {
    atras(ui, area);
    let mut ui = filho(ui, "parte", area);
    let ui = &mut ui;
    visual::com(Rc::clone(v), || {
        let dentro = area.shrink(14.0);
        match parte {
            Parte::Window => caixa(
                ui.painter(),
                Rect::from_center_size(area.center(), vec2(280.0, 92.0)),
                &v.e.window,
                v,
            ),
            Parte::Panel => caixa(
                ui.painter(),
                Rect::from_center_size(area.center(), vec2(280.0, 92.0)),
                &v.e.panel,
                v,
            ),
            Parte::Video => {
                let lugar = Rect::from_center_size(area.center(), vec2(170.0, 96.0));
                video(ui, lugar, v);
            }
            Parte::Sidebar => {
                let lugar = Rect::from_center_size(
                    area.center(),
                    vec2(v.e.largura_da_coluna, dentro.height()),
                );
                coluna(ui, lugar, v, &fontes());
            }
            Parte::Titlebar => {
                let lugar = Rect::from_center_size(area.center(), vec2(dentro.width(), 36.0));
                let mut fundo = v.e.window.clone();
                fundo.borda.raio = 8.0;
                caixa(ui.painter(), lugar, &fundo, v);
                barra(ui, lugar, v, true);
            }
            Parte::Home | Parte::Icon => {
                let mut pequeno = Visual::novo(&stream_tema::Folha::default(), Tela::Start, None);
                pequeno.e = v.e.clone();
                pequeno.imagem.clone_from(&v.imagem);
                pequeno.escala = 0.8;
                visual::com(Rc::new(pequeno), || {
                    let mut dentro = filho(ui, "inicio pequeno", area);
                    crate::app::tela_inicial(&mut dentro, area.expand(16.0));
                });
            }
            Parte::Button => {
                caixa(ui.painter(), dentro, &v.e.panel, v);
                let mut linha = ui.new_child(
                    UiBuilder::new()
                        .id_salt("botoes")
                        .max_rect(dentro.shrink(16.0))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                c::botao(&mut linha, t(T::CopiarConvite));
                c::Botao::novo(t(T::Conectar))
                    .cara(Cara::Primario)
                    .mostrar(&mut linha);
            }
            Parte::Heading | Parte::Text => {
                caixa(ui.painter(), dentro, &v.e.panel, v);
                let mut dentro = filho(ui, "texto", dentro.shrink(12.0));
                c::titulo(&mut dentro, t(T::AbaPerfil));
                c::apoio(&mut dentro, t(T::SeuNomeExplica));
            }
        }
    });
}

fn fontes() -> [(String, Icone); 4] {
    [
        (tf(T::TelaNumero, &[("n", &1)]), Icone::Tv),
        (tf(T::TelaNumero, &[("n", &2)]), Icone::Tv),
        ("Brave".into(), Icone::Janela),
        ("Discord".into(), Icone::Janela),
    ]
}

fn video(ui: &Ui, area: Rect, v: &Visual) {
    let raio = v.e.video.raio.min(area.size().min_elem() / 2.0) as u8;
    ui.painter()
        .rect_filled(area, raio, egui::Color32::from_rgb(0x3a, 0x4a, 0x66));
    so_borda(ui.painter(), area, &v.e.video);
}

/// A coluna com alguns itens, em pé ou deitada.
fn coluna(ui: &Ui, area: Rect, v: &Visual, itens: &[(String, Icone)]) {
    let p = ui.painter().with_clip_rect(area.expand(12.0));
    caixa(&p, area, &v.e.sidebar.1, v);
    let c = cor(v.e.sidebar.0.cor);
    let deitada = area.width() > area.height() * 2.5;
    let mut em = area.min + Vec2::splat(6.0);
    for (i, (nome, icone)) in itens.iter().enumerate() {
        let galera = p.layout_job(trabalho(nome, &v.e.sidebar.0, v.e.sidebar.0.tamanho, c));
        let com_icone = v.e.icon.aparece(OndeIcone::Coluna);
        let mut largura = galera.size().x + 20.0 + if com_icone { 24.0 } else { 0.0 };
        if !deitada {
            largura = area.width() - 12.0;
        }
        let linha = Rect::from_min_size(em, vec2(largura, 30.0));
        if !area.contains_rect(linha) {
            break;
        }
        if i == 0 {
            p.rect_filled(linha, 7, c.gamma_multiply(0.14));
        }
        let mut x = linha.left() + 10.0;
        if com_icone {
            icones::com_estilo(
                &p,
                Rect::from_center_size(pos2(x + 8.0, linha.center().y), Vec2::splat(16.0)),
                *icone,
                cor(v.e.icon.cor),
                v.e.icon.estilo,
            );
            x += 24.0;
        }
        p.galley(pos2(x, linha.center().y - galera.size().y / 2.0), galera, c);
        if deitada {
            em.x = linha.right() + 4.0;
        } else {
            em.y = linha.bottom() + 2.0;
        }
    }
}

fn barra(ui: &Ui, area: Rect, v: &Visual, ao_vivo: bool) {
    let c = cor(v.e.titlebar.cor);
    for (i, icone) in [Icone::Fechar, Icone::Retangulo, Icone::Minimizar]
        .into_iter()
        .enumerate()
    {
        icones::desenhar(
            ui.painter(),
            Rect::from_center_size(
                pos2(area.right() - 20.0 - 34.0 * i as f32, area.center().y),
                Vec2::splat(11.0),
            ),
            icone,
            c,
        );
    }
    if !ao_vivo {
        return;
    }
    let mut x = area.left() + 14.0;
    if v.e.icon.aparece(OndeIcone::Barra) {
        icones::com_estilo(
            ui.painter(),
            Rect::from_center_size(pos2(x + 8.0, area.center().y), Vec2::splat(16.0)),
            v.e.icon.transmitir.into(),
            cor(v.e.icon.cor),
            v.e.icon.estilo,
        );
        x += 24.0;
    }
    let galera = ui.painter().layout_job(trabalho(
        t(T::AoVivo),
        &v.e.titlebar,
        v.e.titlebar.tamanho,
        c,
    ));
    ui.painter().galley(
        Pos2::new(x, area.center().y - galera.size().y / 2.0),
        galera,
        c,
    );
}

/// A janela inteira de uma tela.
pub fn janela(ui: &mut Ui, area: Rect, tela: Tela, v: &Rc<Visual>) {
    atras(ui, area);
    let area = area.shrink(10.0);
    let mut ui = filho(ui, "janela", area);
    let ui = &mut ui;
    visual::com(Rc::clone(v), || {
        caixa(ui.painter(), area, &v.e.window, v);
        let topo = area.with_max_y(area.top() + 32.0);
        barra(ui, topo, v, tela != Tela::Start);
        let dentro = area.with_min_y(topo.bottom());
        match tela {
            Tela::Start => {
                let mut f = filho(ui, "inicio", dentro);
                crate::app::tela_inicial(&mut f, dentro);
            }
            Tela::Settings => configuracoes(ui, dentro.shrink(12.0), v),
            Tela::Broadcast => transmitir(ui, dentro.shrink(12.0), v),
            Tela::Watch => assistir(ui, dentro.shrink(12.0), v),
        }
        // Nada aqui responde ao clique: uma área por cima fica com ele.
        ui.interact(area, ui.scope_id().with("tampa"), Sense::click());
    });
}

/// Separa a coluna do resto do painel, do lado que o tema pede.
fn com_coluna(ui: &Ui, area: Rect, v: &Visual, itens: &[(String, Icone)]) -> Rect {
    let (mut c, mut resto) = (area, area);
    let largura = v.e.largura_da_coluna.min(area.width() * 0.35);
    match v.e.lado_da_coluna {
        Lado::Esquerda => {
            c.max.x = c.left() + largura;
            resto.min.x = c.right();
        }
        Lado::Direita => {
            c.min.x = c.right() - largura;
            resto.max.x = c.left();
        }
        Lado::Topo => {
            c.max.y = c.top() + 42.0;
            resto.min.y = c.bottom();
        }
        Lado::Baixo => {
            c.min.y = c.bottom() - 42.0;
            resto.max.y = c.top();
        }
    }
    coluna(ui, c, v, itens);
    resto
}

fn configuracoes(ui: &mut Ui, area: Rect, v: &Visual) {
    caixa(ui.painter(), area, &v.e.panel, v);
    let itens = [
        (T::AbaPerfil, Icone::Pessoa),
        (T::AbaAparencia, Icone::Paleta),
        (T::AbaConexao, Icone::Raio),
        (T::AbaSobre, Icone::Info),
    ]
    .map(|(n, i)| (t(n).to_string(), i));
    let resto = com_coluna(ui, area, v, &itens);
    let mut f = filho(ui, "conteudo", resto.shrink(16.0));
    c::titulo(&mut f, t(T::AbaPerfil));
    c::apoio(&mut f, t(T::SeuNomeExplica));
    let mut ligado = true;
    c::interruptor(&mut f, &mut ligado, "");
    c::botao(&mut f, t(T::AbrirPasta));
}

/// Os botões de uma tela, com as mudanças da linguagem de botões.
fn barra_de_botoes(ui: &mut Ui, area: Rect, padroes: &[Padrao]) {
    let mut f = ui.new_child(
        UiBuilder::new()
            .id_salt("botoes da previa")
            .max_rect(area)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let estreita = area.width() < 620.0;
    botoes::barra(&mut f, padroes, Lugar::Esquerda, estreita);
    f.with_layout(Layout::right_to_left(Align::Center), |ui| {
        botoes::barra(ui, padroes, Lugar::Direita, estreita);
    });
}

fn transmitir(ui: &mut Ui, area: Rect, v: &Visual) {
    let topo = area.with_max_y(area.top() + 40.0);
    barra_de_botoes(
        ui,
        topo,
        &[
            Padrao::novo(Acao::Organizar, t(T::Organizar), Icone::Organizar).cara(Cara::Leve),
            Padrao::novo(Acao::CopiarConvite, t(T::CopiarConvite), Icone::Copiar),
            Padrao::novo(Acao::Pausar, t(T::Pausar), Icone::Pausar),
            Padrao::novo(Acao::Encerrar, t(T::EncerrarStream), Icone::Parar).cara(Cara::Perigo),
        ],
    );
    let corpo = area.with_min_y(topo.bottom() + 6.0);
    caixa(ui.painter(), corpo, &v.e.panel, v);
    let resto = com_coluna(ui, corpo, v, &fontes()).shrink(12.0);
    let mut f = filho(ui, "legenda", resto.with_max_y(resto.top() + 26.0));
    c::apoio(&mut f, &tf(T::NPessoas, &[("n", &2)]));
    let lugar = resto.with_min_y(resto.top() + 30.0);
    video(ui, crate::transmitir::encaixar(lugar, vec2(16.0, 9.0)), v);
}

fn assistir(ui: &mut Ui, area: Rect, v: &Visual) {
    let topo = area.with_max_y(area.top() + 40.0);
    barra_de_botoes(
        ui,
        topo,
        &[
            Padrao::novo(Acao::Mudo, t(T::TirarSom), Icone::Som),
            Padrao::novo(Acao::QuemAssiste, t(T::QuemAssiste), Icone::Pessoas),
            Padrao::novo(Acao::Pip, t(T::Pip), Icone::Pip),
            Padrao::novo(Acao::TelaCheia, t(T::TelaCheia), Icone::TelaCheia),
            Padrao::novo(Acao::Sair, t(T::Sair), Icone::Parar).cara(Cara::Perigo),
        ],
    );
    let corpo = area.with_min_y(topo.bottom() + 6.0);
    caixa(ui.painter(), corpo, &v.e.panel, v);
    video(
        ui,
        crate::transmitir::encaixar(corpo.shrink(12.0), vec2(16.0, 9.0)),
        v,
    );
}
