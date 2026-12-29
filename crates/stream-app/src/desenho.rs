//! Apontar e desenhar por cima do vídeo: a barra de ferramentas, o gesto do mouse e a pintura
//! dos traços de todos. O vídeo não muda: cada app desenha por cima da imagem que mostra.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, Key, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2,
};
use stream_net::Permissao;
use stream_net::desenho::{
    Comando, DURACAO_DA_MARCA, Forma, Lousa, MAX_LETRAS, MAX_PONTOS_POR_MENSAGEM, Ponto, Traco,
};

use crate::textos::{T, t};
use crate::visual::componentes::{Botao, Cara};
use crate::visual::icones::Icone;
use crate::visual::{atual, cor};

/// De quanto em quanto tempo mandar os pontos novos de um traço.
const INTERVALO: Duration = Duration::from_millis(30);

const CORES: [[u8; 3]; 8] = [
    [0xff, 0x4d, 0x4d],
    [0xff, 0x9f, 0x0a],
    [0xff, 0xd6, 0x0a],
    [0x32, 0xd7, 0x4b],
    [0x40, 0xc8, 0xff],
    [0x7d, 0x7a, 0xff],
    [0xff, 0x6e, 0xc7],
    [0xff, 0xff, 0xff],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ferramenta {
    Selecionar,
    Apontar,
    Forma(Forma),
    Borracha,
}

const FERRAMENTAS: [(Ferramenta, Icone, T); 10] = [
    (
        Ferramenta::Selecionar,
        Icone::Selecionar,
        T::DesenhoSelecionar,
    ),
    (Ferramenta::Apontar, Icone::Apontar, T::DesenhoApontar),
    (
        Ferramenta::Forma(Forma::Lapis),
        Icone::Lapis,
        T::DesenhoLapis,
    ),
    (
        Ferramenta::Forma(Forma::MarcaTexto),
        Icone::MarcaTexto,
        T::DesenhoMarcaTexto,
    ),
    (
        Ferramenta::Forma(Forma::Linha),
        Icone::Linha,
        T::DesenhoLinha,
    ),
    (Ferramenta::Forma(Forma::Seta), Icone::Seta, T::DesenhoSeta),
    (
        Ferramenta::Forma(Forma::Retangulo),
        Icone::Retangulo,
        T::DesenhoRetangulo,
    ),
    (
        Ferramenta::Forma(Forma::Circulo),
        Icone::Circulo,
        T::DesenhoCirculo,
    ),
    (
        Ferramenta::Forma(Forma::Texto),
        Icone::Texto,
        T::DesenhoTexto,
    ),
    (Ferramenta::Borracha, Icone::Borracha, T::DesenhoBorracha),
];

/// O que a pessoa está fazendo com o desenho.
pub struct Prancheta {
    ferramenta: Ferramenta,
    cor: [u8; 3],
    espessura: u8,
    proximo: u32,
    /// Traço em andamento: o número, os pontos ainda não enviados e o último envio.
    fazendo: Option<(u32, Vec<Ponto>, Instant)>,
    /// Texto sendo escrito, no lugar do clique.
    escrevendo: Option<(Ponto, String)>,
    selecionado: Option<(u64, u32)>,
}

impl Prancheta {
    /// `cor`: posição na lista de cores, para cada pessoa começar com uma.
    pub fn nova(cor: usize) -> Self {
        Self {
            ferramenta: Ferramenta::Apontar,
            cor: CORES[cor % CORES.len()],
            espessura: 4,
            // Números diferentes a cada vez, para não repetir os de antes de reconectar.
            proximo: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_millis() as u32),
            fazendo: None,
            escrevendo: None,
            selecionado: None,
        }
    }

    /// A barra vertical, para caber em `altura`. `limpar_tudo`: quem transmite limpa os traços de todos.
    pub fn barra(
        &mut self,
        ui: &mut egui::Ui,
        permissao: Permissao,
        limpar_tudo: bool,
        altura: f32,
    ) -> Vec<Comando> {
        let mut comandos = Vec::new();
        // Em janela baixa os botões encolhem, para a barra caber inteira.
        let lado = vec2(32.0, ((altura - 34.0) / 14.0 - 2.0).clamp(22.0, 32.0));
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        for (ferramenta, icone, nome) in FERRAMENTAS {
            let pode = permissao == Permissao::Desenhar || ferramenta == Ferramenta::Apontar;
            if Botao::icone(icone, t(nome))
                .cara(Cara::Leve)
                .minimo(lado)
                .ativo(pode)
                .selecionado(self.ferramenta == ferramenta)
                .mostrar(ui)
                .clicked()
            {
                self.ferramenta = ferramenta;
                self.selecionado = None;
                self.escrevendo = None;
            }
        }
        if permissao < Permissao::Desenhar {
            self.ferramenta = Ferramenta::Apontar;
            return comandos;
        }
        ui.separator();
        // Cor e espessura.
        let (area, resposta) = ui.allocate_exact_size(lado, Sense::click());
        ui.painter()
            .circle_filled(area.center(), 9.0, cor_do_traco(self.cor));
        ui.painter()
            .circle_stroke(area.center(), 9.0, Stroke::new(1.0, atual().linha()));
        let resposta = resposta.on_hover_text(t(T::DesenhoCor));
        egui::Popup::menu(&resposta)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.horizontal(|ui| {
                    for c in CORES {
                        let (area, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                        ui.painter()
                            .circle_filled(area.center(), 9.0, cor_do_traco(c));
                        if c == self.cor {
                            ui.painter().circle_stroke(
                                area.center(),
                                11.0,
                                Stroke::new(2.0, atual().texto()),
                            );
                        }
                        if r.clicked() {
                            self.cor = c;
                        }
                    }
                });
                let mut espessura = f32::from(self.espessura);
                crate::visual::componentes::apoio(ui, t(T::DesenhoEspessura));
                crate::visual::componentes::deslizador(ui, &mut espessura, 1.0..=20.0, 1.0, "");
                self.espessura = espessura as u8;
            });
        ui.separator();
        if Botao::icone(Icone::Desfazer, t(T::DesenhoDesfazer))
            .cara(Cara::Leve)
            .minimo(lado)
            .mostrar(ui)
            .clicked()
        {
            comandos.push(Comando::Desfazer);
        }
        let nome = if limpar_tudo {
            T::DesenhoLimparTudo
        } else {
            T::DesenhoLimparMeus
        };
        if Botao::icone(Icone::Limpar, t(nome))
            .cara(Cara::Leve)
            .minimo(lado)
            .mostrar(ui)
            .clicked()
        {
            comandos.push(Comando::Limpar { autor: None });
        }
        comandos
    }

    /// Lê o mouse sobre a imagem e devolve o que mandar. `eu` é o número desta pessoa e
    /// `apaga_de_todos` diz se ela mexe nos traços dos outros; `quadro`, o momento do vídeo.
    pub fn usar(
        &mut self,
        ui: &mut egui::Ui,
        imagem: Rect,
        permissao: Permissao,
        lousa: &Lousa,
        (eu, apaga_de_todos): (u64, bool),
        quadro: i64,
    ) -> Vec<Comando> {
        let mut comandos = Vec::new();
        if permissao < Permissao::Apontar {
            self.fazendo = None;
            self.escrevendo = None;
            return comandos;
        }
        let resposta = ui.interact(
            imagem,
            ui.scope_id().with("prancheta"),
            Sense::click_and_drag(),
        );
        let em = |p: Pos2| -> Ponto {
            [
                ((p.x - imagem.left()) / imagem.width()).clamp(0.0, 1.0),
                ((p.y - imagem.top()) / imagem.height()).clamp(0.0, 1.0),
            ]
        };
        let ponteiro = resposta.interact_pointer_pos().or(resposta.hover_pos());
        let ferramenta = if permissao == Permissao::Desenhar {
            self.ferramenta
        } else {
            Ferramenta::Apontar
        };
        if resposta.hovered() {
            ui.ctx().set_cursor_icon(match ferramenta {
                Ferramenta::Selecionar => egui::CursorIcon::Default,
                Ferramenta::Forma(Forma::Texto) => egui::CursorIcon::Text,
                _ => egui::CursorIcon::Crosshair,
            });
        }
        match ferramenta {
            Ferramenta::Apontar => {
                if let Some(p) =
                    ponteiro.filter(|_| resposta.is_pointer_button_down_on() || resposta.clicked())
                {
                    // Arrastar com o botão apertado leva a marca junto.
                    let agora = Instant::now();
                    let passou = self
                        .fazendo
                        .as_ref()
                        .is_none_or(|(.., t)| t.elapsed() >= INTERVALO);
                    if passou || resposta.clicked() {
                        self.fazendo = Some((0, Vec::new(), agora));
                        comandos.push(Comando::Apontar { em: em(p), quadro });
                    }
                }
            }
            Ferramenta::Selecionar => {
                if let Some(p) = ponteiro.filter(|_| resposta.clicked()) {
                    self.selecionado = achar(lousa, imagem, p, (eu, apaga_de_todos));
                }
                let apagar =
                    ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace));
                if apagar && let Some((autor, id)) = self.selecionado.take() {
                    comandos.push(Comando::Apagar { autor, id });
                }
                if let Some(traco) = self
                    .selecionado
                    .and_then(|s| lousa.tracos.iter().find(|t| (t.autor, t.id) == s))
                {
                    ui.painter().rect_stroke(
                        limites(traco, imagem).expand(6.0),
                        4,
                        Stroke::new(1.5, Color32::WHITE),
                        egui::StrokeKind::Outside,
                    );
                }
            }
            Ferramenta::Borracha => {
                let apertado = resposta.is_pointer_button_down_on() || resposta.clicked();
                if let Some(p) = ponteiro.filter(|_| apertado)
                    && let Some((autor, id)) = achar(lousa, imagem, p, (eu, apaga_de_todos))
                {
                    comandos.push(Comando::Apagar { autor, id });
                }
            }
            Ferramenta::Forma(Forma::Texto) => {
                if let Some(p) = ponteiro.filter(|_| resposta.clicked()) {
                    comandos.extend(self.terminar_texto());
                    self.escrevendo = Some((em(p), String::new()));
                }
                comandos.extend(self.caixa_de_texto(ui, imagem));
            }
            Ferramenta::Forma(forma) => {
                if resposta.drag_started_by(egui::PointerButton::Primary)
                    && let Some(p) = ui.input(|i| i.pointer.press_origin())
                {
                    self.proximo = self.proximo.wrapping_add(1);
                    comandos.push(self.comecar(forma, em(p), String::new()));
                    self.fazendo = Some((self.proximo, Vec::new(), Instant::now()));
                }
                if let Some((id, pontos, envio)) = &mut self.fazendo {
                    if let Some(p) = ponteiro {
                        let p = em(p);
                        let livre = matches!(forma, Forma::Lapis | Forma::MarcaTexto);
                        if !livre {
                            // As outras formas só têm a ponta de agora.
                            pontos.clear();
                        }
                        if pontos.last() != Some(&p) {
                            pontos.push(p);
                        }
                    }
                    let acabou = !resposta.dragged();
                    let cheio = pontos.len() >= MAX_PONTOS_POR_MENSAGEM - 1;
                    if !pontos.is_empty() && (acabou || cheio || envio.elapsed() >= INTERVALO) {
                        comandos.push(Comando::Continuar {
                            id: *id,
                            pontos: std::mem::take(pontos),
                        });
                        *envio = Instant::now();
                    }
                    if acabou {
                        self.fazendo = None;
                    }
                }
            }
        }
        comandos
    }

    fn comecar(&self, forma: Forma, em: Ponto, texto: String) -> Comando {
        Comando::Comecar {
            id: self.proximo,
            forma,
            cor: self.cor,
            espessura: self.espessura,
            em,
            texto,
        }
    }

    fn terminar_texto(&mut self) -> Option<Comando> {
        let (em, texto) = self.escrevendo.take()?;
        if texto.trim().is_empty() {
            return None;
        }
        self.proximo = self.proximo.wrapping_add(1);
        Some(self.comecar(Forma::Texto, em, texto))
    }

    fn caixa_de_texto(&mut self, ui: &mut egui::Ui, imagem: Rect) -> Option<Comando> {
        let (em, texto) = self.escrevendo.as_mut()?;
        let onde = na_tela(*em, imagem);
        let resposta = egui::Area::new(ui.scope_id().with("texto do desenho"))
            .fixed_pos(onde)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                ui.add(
                    egui::TextEdit::singleline(texto)
                        .char_limit(MAX_LETRAS)
                        .desired_width(180.0)
                        .hint_text(t(T::DesenhoEscreva)),
                )
            })
            .inner;
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.escrevendo = None;
            return None;
        }
        if resposta.lost_focus() {
            return self.terminar_texto();
        }
        resposta.request_focus();
        None
    }
}

fn cor_do_traco([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn na_tela(p: Ponto, imagem: Rect) -> Pos2 {
    pos2(
        imagem.left() + p[0] * imagem.width(),
        imagem.top() + p[1] * imagem.height(),
    )
}

/// Largura das letras e altura, em pontos, de um texto desenhado.
fn tamanho_do_texto(traco: &Traco, imagem: Rect) -> f32 {
    (imagem.width() * (0.014 + f32::from(traco.espessura) * 0.0015)).clamp(9.0, 90.0)
}

fn limites(traco: &Traco, imagem: Rect) -> Rect {
    let mut r = Rect::NOTHING;
    for p in &traco.pontos {
        r.extend_with(na_tela(*p, imagem));
    }
    if traco.forma == Forma::Texto {
        let alto = tamanho_do_texto(traco, imagem);
        let largo = alto * 0.55 * traco.texto.chars().count() as f32;
        r.extend_with(r.min + vec2(largo, alto * 1.2));
    }
    r
}

/// O traço de cima que passa perto do ponto e que a pessoa pode apagar.
fn achar(lousa: &Lousa, imagem: Rect, p: Pos2, (eu, todos): (u64, bool)) -> Option<(u64, u32)> {
    let perto = |t: &Traco| {
        let folga = 8.0 + f32::from(t.espessura) / 1000.0 * imagem.width() / 2.0;
        if t.forma == Forma::Texto {
            return limites(t, imagem).expand(4.0).contains(p);
        }
        contorno(t, imagem)
            .windows(2)
            .any(|w| distancia(p, w[0], w[1]) <= folga)
    };
    lousa
        .tracos
        .iter()
        .rev()
        .filter(|t| todos || t.autor == eu)
        .find(|t| perto(t))
        .map(|t| (t.autor, t.id))
}

fn distancia(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Os pontos da linha que forma o traço, já na tela.
fn contorno(traco: &Traco, imagem: Rect) -> Vec<Pos2> {
    let pontos: Vec<Pos2> = traco.pontos.iter().map(|p| na_tela(*p, imagem)).collect();
    let (Some(a), Some(b)) = (pontos.first().copied(), pontos.last().copied()) else {
        return pontos;
    };
    match traco.forma {
        Forma::Lapis | Forma::MarcaTexto | Forma::Texto => {
            if pontos.len() == 1 {
                vec![a, a + vec2(0.1, 0.0)]
            } else {
                pontos
            }
        }
        Forma::Linha | Forma::Seta => vec![a, b],
        Forma::Retangulo => vec![a, pos2(b.x, a.y), b, pos2(a.x, b.y), a],
        Forma::Circulo => {
            let r = Rect::from_two_pos(a, b);
            (0..=40)
                .map(|i| {
                    let g = i as f32 / 40.0 * std::f32::consts::TAU;
                    r.center() + vec2(g.cos() * r.width() / 2.0, g.sin() * r.height() / 2.0)
                })
                .collect()
        }
    }
}

/// Pinta tudo o que está desenhado sobre a imagem.
pub fn pintar(p: &Painter, imagem: Rect, lousa: &Lousa) {
    let p = p.with_clip_rect(imagem);
    for traco in &lousa.tracos {
        let c = cor_do_traco(traco.cor);
        let largura = (f32::from(traco.espessura) / 1000.0 * imagem.width()).max(1.5);
        if traco.forma == Forma::Texto {
            let Some(em) = traco.pontos.first() else {
                continue;
            };
            let v = atual();
            let mut fonte = v.e.text.clone();
            fonte.peso = 600;
            let tamanho = tamanho_do_texto(traco, imagem);
            let onde = na_tela(*em, imagem);
            // Sombra para ler por cima de qualquer cor.
            for (deslocar, c) in [(1.5, Color32::from_black_alpha(160)), (0.0, c)] {
                let galera =
                    p.layout_job(crate::visual::trabalho(&traco.texto, &fonte, tamanho, c));
                p.galley(onde + vec2(deslocar, deslocar), galera, c);
            }
            continue;
        }
        let linha = contorno(traco, imagem);
        let (pincel, linha) = if traco.forma == Forma::MarcaTexto {
            (Stroke::new(largura * 4.0, c.gamma_multiply(0.38)), linha)
        } else {
            (Stroke::new(largura, c), linha)
        };
        if traco.forma == Forma::Seta
            && let [a, b] = linha[..]
            && a != b
        {
            let direcao = (b - a).normalized();
            let ponta = (largura * 4.0).max(10.0);
            for lado in [direcao.rot90(), -direcao.rot90()] {
                p.line_segment([b, b - direcao * ponta + lado * ponta * 0.6], pincel);
            }
        }
        p.add(Shape::line(linha, pincel));
    }
    for marca in &lousa.marcas {
        let idade = marca.desde.elapsed().as_secs_f32() / DURACAO_DA_MARCA.as_secs_f32();
        if idade >= 1.0 {
            continue;
        }
        let onde = na_tela(marca.em, imagem);
        let c = cor_do_traco(CORES[marca.autor as usize % CORES.len()])
            .gamma_multiply(1.0 - idade * idade);
        p.circle_filled(onde, 5.0, c);
        p.circle_stroke(onde, 8.0 + idade * 18.0, Stroke::new(2.5, c));
        let v = atual();
        let galera = p.layout_job(crate::visual::trabalho(
            &marca.nome,
            &v.e.text,
            13.0,
            Color32::WHITE,
        ));
        let area = Align2::LEFT_CENTER
            .anchor_size(onde + vec2(16.0, -16.0), galera.size() + vec2(12.0, 6.0));
        p.rect_filled(
            area,
            6,
            cor(stream_tema::Cor([20, 20, 22, 210])).gamma_multiply(1.0 - idade * idade),
        );
        p.galley(area.min + vec2(6.0, 3.0), galera, Color32::WHITE);
        p.ctx().request_repaint();
    }
}
