//! Os menus do editor: cada um lê o rascunho e devolve mudanças na mesma linguagem do código.

use eframe::egui::{self, Id, Ui, vec2};
use stream_tema::{
    Alinhar, EstiloDeIcone, Glifo, LetrasEm, OndeIcone, Parte, Pintura, PosicaoDoIcone, Posicionar,
    Sombra, TamanhoDaImagem, Tela, TipoDeBorda,
};

use super::{Editor, Esperando, escolher_cor, nome_da_parte, nome_da_tela};
use crate::arquivos;
use crate::textos::{T, t};
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;

/// As partes com texto; `None` são todas.
pub fn partes_do_texto(onde: Option<Parte>) -> Vec<Parte> {
    onde.map_or_else(
        || {
            vec![
                Parte::Heading,
                Parte::Text,
                Parte::Button,
                Parte::Sidebar,
                Parte::Titlebar,
            ]
        },
        |p| vec![p],
    )
}

fn legenda(ui: &mut Ui, nome: T) {
    ui.add_space(2.0);
    c::apoio(ui, t(nome));
}

/// Escolha entre valores da linguagem. Devolve o novo valor.
fn segmento(ui: &mut Ui, nome: T, agora: &str, lista: &[(&str, T)]) -> Option<String> {
    legenda(ui, nome);
    let mut valor = agora.to_string();
    let lista: Vec<_> = lista
        .iter()
        .map(|(v, n)| (v.to_string(), t(*n).to_string()))
        .collect();
    ui.push_id(nome, |ui| c::opcoes(ui, &mut valor, &lista))
        .inner
        .then_some(valor)
}

fn faixa(
    ui: &mut Ui,
    nome: T,
    agora: f32,
    limites: std::ops::RangeInclusive<f32>,
    passo: f64,
    unidade: &str,
) -> Option<String> {
    legenda(ui, nome);
    let mut valor = agora;
    c::deslizador(ui, &mut valor, limites, passo, &format!(" {unidade}"))
        .changed()
        .then(|| format!("{}{unidade}", (valor * 10.0).round() / 10.0))
}

fn cor(ui: &mut Ui, nome: T, agora: stream_tema::Cor) -> Option<String> {
    legenda(ui, nome);
    escolher_cor(ui, t(nome), agora, true).map(stream_tema::Cor::escrever)
}

impl Editor {
    /// Os valores que os menus mostram: os da tela escolhida, ou os gerais.
    fn valores(&self) -> stream_tema::Estilos {
        self.rascunho.tema.estilo.estilos(self.vale)
    }

    pub(super) fn menu_de_texto(&mut self, ui: &mut Ui) {
        legenda(ui, T::Onde);
        let mut lista = vec![(None, t(T::TudoJunto).to_string())];
        lista.extend(
            partes_do_texto(None)
                .into_iter()
                .map(|p| (Some(p), t(nome_da_parte(p)).into())),
        );
        c::opcoes(ui, &mut self.onde_texto, &lista);
        let e = self.valores();
        let f = match self.onde_texto {
            None | Some(Parte::Text) => &e.text,
            Some(Parte::Button) => &e.button.0,
            Some(Parte::Sidebar) => &e.sidebar.0,
            Some(Parte::Titlebar) => &e.titlebar,
            Some(_) => &e.heading,
        };
        let mut mudanca: Option<(&str, String)> = None;
        let mut por = |nome: &'static str, valor: Option<String>| {
            if let Some(valor) = valor {
                mudanca = Some((nome, valor));
            }
        };
        let largura = ui.available_width();
        let mut nova_fonte = None;
        let nome_da_familia = |f: &str| -> String {
            if f == "system-ui" {
                t(T::DoSistema).into()
            } else {
                f.into()
            }
        };
        c::seletor(
            ui,
            t(T::Fonte),
            &nome_da_familia(&f.familia),
            largura,
            |ui| {
                for familia in &self.fontes {
                    if c::item(ui, &nome_da_familia(familia), f.familia == *familia).clicked() {
                        nova_fonte = Some(familia.clone());
                    }
                }
            },
        );
        por("font-family", nova_fonte);
        if Botao::novo(t(T::FonteDoPc))
            .com_icone(Icone::Arquivo)
            .mostrar(ui)
            .clicked()
        {
            self.esperando = Some(Esperando::Fonte(arquivos::Pedido::abrir(
                ui.ctx(),
                t(T::Fonte),
                &["ttf", "otf"],
                crate::visual::MAXIMO_DA_FONTE,
            )));
        }
        por(
            "font-size",
            faixa(ui, T::Tamanho, f.tamanho, 8.0..=48.0, 1.0, "px"),
        );
        por("color", cor(ui, T::Cor, f.cor));
        por(
            "font-weight",
            segmento(
                ui,
                T::Peso,
                &f.peso.to_string(),
                &[
                    ("300", T::PesoLeve),
                    ("400", T::PesoNormal),
                    ("500", T::PesoMedio),
                    ("600", T::PesoSemi),
                    ("700", T::PesoNegrito),
                    ("800", T::PesoExtra),
                ],
            ),
        );
        por(
            "font-style",
            segmento(
                ui,
                T::Inclinacao,
                if f.italico { "italic" } else { "normal" },
                &[("normal", T::Reto), ("italic", T::Italico)],
            ),
        );
        por(
            "text-transform",
            segmento(
                ui,
                T::Letras,
                f.letras.nome(),
                &[
                    (LetrasEm::Normal.nome(), T::ComoEscrito),
                    (LetrasEm::Maiusculas.nome(), T::Maiusculas),
                    (LetrasEm::Minusculas.nome(), T::Minusculas),
                ],
            ),
        );
        por(
            "letter-spacing",
            faixa(ui, T::EspacoEntreLetras, f.espaco, -2.0..=8.0, 0.5, "px"),
        );
        if let Some((nome, valor)) = mudanca {
            let mudancas: Vec<_> = partes_do_texto(self.onde_texto)
                .into_iter()
                .map(|p| (p, nome, valor.clone()))
                .collect();
            self.mudar(Id::unique((nome, self.onde_texto)), &mudancas);
        }
    }

    pub(super) fn menu_de_icones(&mut self, ui: &mut Ui) {
        let i = self.valores().icon;
        let mut mudancas: Vec<(&str, String)> = Vec::new();
        if let Some(v) = segmento(
            ui,
            T::Tipo,
            i.estilo.nome(),
            &[
                (EstiloDeIcone::Nenhum.nome(), T::SemIcones),
                (EstiloDeIcone::Fino.nome(), T::IconeFino),
                (EstiloDeIcone::Linha.nome(), T::IconeLinha),
                (EstiloDeIcone::Grosso.nome(), T::IconeGrosso),
                (EstiloDeIcone::Cheio.nome(), T::IconeCheio),
                (EstiloDeIcone::DoisTons.nome(), T::IconeDoisTons),
            ],
        ) {
            mudancas.push(("style", v));
        }
        legenda(ui, T::OndeMostrar);
        ui.horizontal_wrapped(|ui| {
            for (onde, nome) in [
                (OndeIcone::Botoes, T::ParteBotoes),
                (OndeIcone::Coluna, T::ParteColuna),
                (OndeIcone::Titulos, T::ParteTitulos),
                (OndeIcone::Barra, T::ParteBarra),
            ] {
                let marcado = i.onde.contains(&onde);
                if Botao::novo(t(nome))
                    .cara(if marcado {
                        Cara::Primario
                    } else {
                        Cara::Normal
                    })
                    .minimo(vec2(0.0, 32.0))
                    .mostrar(ui)
                    .clicked()
                {
                    let novos: Vec<&str> = OndeIcone::TODOS
                        .iter()
                        .filter(|o| i.onde.contains(o) != (**o == onde))
                        .map(|o| o.nome())
                        .collect();
                    mudancas.push((
                        "show",
                        if novos.is_empty() {
                            "none".into()
                        } else {
                            novos.join(" ")
                        },
                    ));
                }
            }
        });
        legenda(ui, T::TrocarOIcone);
        let telas = [Tela::Broadcast, Tela::Watch, Tela::Settings];
        c::opcoes(
            ui,
            &mut self.qual_icone,
            &telas.map(|x| (x, t(nome_da_tela(x)).to_string())),
        );
        let agora = match self.qual_icone {
            Tela::Watch => i.assistir,
            Tela::Settings => i.configuracoes,
            _ => i.transmitir,
        };
        ui.horizontal_wrapped(|ui| {
            for g in Glifo::TODOS {
                if Botao::icone(g.into(), g.nome())
                    .selecionado(g == agora)
                    .cara(Cara::Leve)
                    .mostrar(ui)
                    .clicked()
                {
                    mudancas.push((self.qual_icone.nome(), g.nome().into()));
                    // Escolher um ícone com eles desligados é querer vê-los.
                    if i.estilo == EstiloDeIcone::Nenhum {
                        mudancas.push(("style", "line".into()));
                    }
                }
            }
        });
        if let Some(v) = faixa(ui, T::Tamanho, i.tamanho, 10.0..=48.0, 1.0, "px") {
            mudancas.push(("size", v));
        }
        if let Some(v) = cor(ui, T::Cor, i.cor) {
            mudancas.push(("color", v));
        }
        if let Some(v) = segmento(
            ui,
            T::PosicaoNoBotao,
            i.posicao.nome(),
            &[
                (PosicaoDoIcone::Antes.nome(), T::AntesDoTexto),
                (PosicaoDoIcone::Depois.nome(), T::DepoisDoTexto),
                (PosicaoDoIcone::EmCima.nome(), T::EmCima),
            ],
        ) {
            mudancas.push(("position", v));
        }
        self.mudar_parte(Parte::Icon, mudancas);
    }

    fn mudar_parte(&mut self, parte: Parte, mudancas: Vec<(&str, String)>) {
        let Some((nome, _)) = mudancas.first() else {
            return;
        };
        let controle = Id::unique((parte, *nome));
        let mudancas: Vec<_> = mudancas.into_iter().map(|(n, v)| (parte, n, v)).collect();
        self.mudar(controle, &mudancas);
    }

    pub(super) fn menu_de_bordas(&mut self, ui: &mut Ui) {
        legenda(ui, T::Onde);
        c::opcoes(
            ui,
            &mut self.onde_borda,
            &[
                Parte::Window,
                Parte::Panel,
                Parte::Sidebar,
                Parte::Button,
                Parte::Video,
            ]
            .map(|p| {
                let nome = if p == Parte::Window {
                    T::ParteJanela
                } else {
                    nome_da_parte(p)
                };
                (p, t(nome).to_string())
            }),
        );
        let e = self.valores();
        let b = match self.onde_borda {
            Parte::Window => &e.window.borda,
            Parte::Panel => &e.panel.borda,
            Parte::Sidebar => &e.sidebar.1.borda,
            Parte::Video => &e.video,
            _ => &e.button.1.borda,
        };
        let mut mudancas: Vec<(&str, String)> = Vec::new();
        if let Some(v) = segmento(
            ui,
            T::Tipo,
            b.tipo.nome(),
            &[
                (TipoDeBorda::Nenhuma.nome(), T::SemBorda),
                (TipoDeBorda::Lisa.nome(), T::BordaLisa),
                (TipoDeBorda::Tracejada.nome(), T::BordaTracejada),
                (TipoDeBorda::Pontilhada.nome(), T::BordaPontilhada),
                (TipoDeBorda::Dupla.nome(), T::BordaDupla),
            ],
        ) {
            // Dupla precisa de três pontos: linha, vão, linha.
            if v == "double" && b.espessura < 3.0 {
                mudancas.push(("border-width", "3px".into()));
            }
            mudancas.push(("border-style", v));
        }
        for (nome, propriedade, agora, maximo) in [
            (T::Espessura, "border-width", b.espessura, 12.0),
            (T::Cantos, "border-radius", b.raio, 40.0),
        ] {
            if let Some(v) = faixa(ui, nome, agora, 0.0..=maximo, 1.0, "px") {
                mudancas.push((propriedade, v));
            }
        }
        if let Some(v) = cor(ui, T::Cor, b.cor) {
            mudancas.push(("border-color", v));
        }
        let efeito = match b.sombras.first() {
            None => "none",
            Some(s) if s.interna => "relevo",
            Some(s) if s.x == 0.0 && s.y == 0.0 => "brilho",
            Some(_) => "sombra",
        };
        let brilho = |c: &str| format!("0 0 22px {c}aa");
        if let Some(v) = segmento(
            ui,
            T::Efeito,
            efeito,
            &[
                ("none", T::Nenhum),
                ("sombra", T::Sombra),
                ("brilho", T::Brilho),
                ("relevo", T::Relevo),
            ],
        ) {
            let [r, g, a, _] = b.cor.0;
            mudancas.push((
                "box-shadow",
                match v.as_str() {
                    "sombra" => "0 12px 32px #00000066".into(),
                    "brilho" => brilho(&stream_tema::Cor::rgb(r, g, a).escrever()),
                    "relevo" => "inset 0 1px 0 #ffffff40, inset 0 -2px 0 #00000055".into(),
                    _ => "none".into(),
                },
            ));
        }
        if efeito == "brilho"
            && let Some(Sombra { cor: c, .. }) = b.sombras.first()
        {
            legenda(ui, T::CorDoBrilho);
            let [r, g, a, _] = c.0;
            let agora = stream_tema::Cor::rgb(r, g, a);
            if let Some(nova) = escolher_cor(ui, "brilho", agora, false) {
                mudancas.push(("box-shadow", brilho(&nova.escrever())));
            }
        }
        self.mudar_parte(self.onde_borda, mudancas);
    }

    pub(super) fn menu_de_fundo(&mut self, ui: &mut Ui) {
        legenda(ui, T::Onde);
        c::opcoes(
            ui,
            &mut self.onde_fundo,
            &[Parte::Window, Parte::Panel, Parte::Sidebar, Parte::Button]
                .map(|p| (p, t(nome_da_parte(p)).to_string())),
        );
        let e = self.valores();
        let f = match self.onde_fundo {
            Parte::Window => &e.window.fundo,
            Parte::Panel => &e.panel.fundo,
            Parte::Sidebar => &e.sidebar.1.fundo,
            _ => &e.button.1.fundo,
        };
        let cores = f.pintura.cores();
        let c1 = cores
            .first()
            .copied()
            .unwrap_or(stream_tema::Cor::rgb(0x24, 0x34, 0x4d));
        let c2 = cores
            .get(1)
            .copied()
            .unwrap_or(stream_tema::Cor::rgb(0x6d, 0x5b, 0xd0));
        let tipo = match &f.pintura {
            Pintura::Cor(_) => "cor",
            Pintura::Linear { .. } | Pintura::Radial(_) => "degrade",
            Pintura::Pontos(..) | Pintura::Grade(..) | Pintura::Listras(..) => "padrao",
            Pintura::Imagem => "imagem",
        };
        let mut nova: Option<Pintura> = None;
        let mut mudancas: Vec<(&str, String)> = Vec::new();
        let mut pedir_imagem = false;
        if let Some(v) = segmento(
            ui,
            T::Tipo,
            tipo,
            &[
                ("cor", T::Cor),
                ("degrade", T::Degrade),
                ("padrao", T::Padronagem),
                ("imagem", T::Imagem),
            ],
        ) {
            match v.as_str() {
                "cor" => nova = Some(Pintura::Cor(c1)),
                "degrade" => {
                    nova = Some(Pintura::Linear {
                        graus: 135.0,
                        cores: vec![c1, c2],
                    });
                }
                "padrao" => nova = Some(Pintura::Pontos(c1, c2)),
                _ if self.rascunho.imagem.is_some() => nova = Some(Pintura::Imagem),
                _ => pedir_imagem = true,
            }
        }
        // Só as duas primeiras cores têm menu; as outras do código continuam como estão.
        let trocar = |i: usize, c: stream_tema::Cor| {
            let mut novas = cores.clone();
            novas.resize(novas.len().max(2), c2);
            novas[i] = c;
            novas
        };
        match &f.pintura {
            Pintura::Cor(agora) => {
                legenda(ui, T::Cor);
                if let Some(c) = escolher_cor(ui, "fundo", *agora, true) {
                    nova = Some(Pintura::Cor(c));
                }
            }
            Pintura::Imagem => {
                pedir_imagem |= c::botao(ui, t(T::EscolherImagem)).clicked();
                c::apoio(ui, t(T::ImagemExplica));
                if let Some(v) = segmento(
                    ui,
                    T::Tamanho,
                    f.tamanho.nome(),
                    &[
                        (TamanhoDaImagem::Cobrir.nome(), T::ImagemCobrir),
                        (TamanhoDaImagem::Caber.nome(), T::ImagemCaber),
                        (TamanhoDaImagem::Repetir.nome(), T::ImagemRepetir),
                    ],
                ) {
                    mudancas.push(("background-size", v));
                }
                if let Some(v) = faixa(ui, T::Desfoque, f.desfoque, 0.0..=30.0, 1.0, "px") {
                    mudancas.push(("background-blur", v));
                }
            }
            pintura => {
                let montar = |pintura: &Pintura, cores: Vec<stream_tema::Cor>| match pintura {
                    Pintura::Linear { graus, .. } => Pintura::Linear {
                        graus: *graus,
                        cores,
                    },
                    Pintura::Radial(_) => Pintura::Radial(cores),
                    Pintura::Grade(..) => Pintura::Grade(cores[0], cores[1]),
                    Pintura::Listras(..) => Pintura::Listras(cores[0], cores[1]),
                    _ => Pintura::Pontos(cores[0], cores[1]),
                };
                let formas: &[(&str, T)] = if tipo == "degrade" {
                    &[("linha", T::EmLinha), ("centro", T::DoCentro)]
                } else {
                    &[
                        ("pontos", T::Pontos),
                        ("grade", T::Grade),
                        ("listras", T::Listras),
                    ]
                };
                let forma = match pintura {
                    Pintura::Linear { .. } => "linha",
                    Pintura::Radial(_) => "centro",
                    Pintura::Grade(..) => "grade",
                    Pintura::Listras(..) => "listras",
                    _ => "pontos",
                };
                if let Some(v) = segmento(ui, T::Forma, forma, formas) {
                    let cores = trocar(0, c1);
                    nova = Some(match v.as_str() {
                        "linha" => Pintura::Linear {
                            graus: 135.0,
                            cores,
                        },
                        "centro" => Pintura::Radial(cores),
                        "grade" => Pintura::Grade(c1, c2),
                        "listras" => Pintura::Listras(c1, c2),
                        _ => Pintura::Pontos(c1, c2),
                    });
                }
                for (i, (nome, agora)) in [(T::PrimeiraCor, c1), (T::SegundaCor, c2)]
                    .into_iter()
                    .enumerate()
                {
                    legenda(ui, nome);
                    if let Some(c) = escolher_cor(ui, t(nome), agora, true) {
                        nova = Some(montar(pintura, trocar(i, c)));
                    }
                }
                if let Pintura::Linear { graus, cores } = pintura
                    && let Some(v) = faixa(ui, T::Direcao, *graus, 0.0..=359.0, 5.0, "°")
                {
                    nova = Some(Pintura::Linear {
                        graus: v.trim_end_matches('°').parse().unwrap_or(*graus),
                        cores: cores.clone(),
                    });
                }
            }
        }
        for (nome, propriedade, agora, limites) in [
            (
                T::Escurecer,
                "background-dim",
                f.escurecer * 100.0,
                0.0..=90.0,
            ),
            (
                T::Opacidade,
                "background-opacity",
                f.opacidade * 100.0,
                0.0..=100.0,
            ),
        ] {
            if let Some(v) = faixa(ui, nome, agora, limites, 1.0, "%") {
                mudancas.push((propriedade, v));
            }
        }
        if let Some(nova) = nova {
            mudancas.push(("background", nova.escrever()));
        }
        if self.onde_fundo == Parte::Window {
            c::apoio(ui, t(T::BarraSegueOFundo));
        }
        self.mudar_parte(self.onde_fundo, mudancas);
        if pedir_imagem {
            self.esperando = Some(Esperando::Imagem(
                arquivos::Pedido::abrir(
                    ui.ctx(),
                    t(T::Imagem),
                    &["png", "jpg", "jpeg"],
                    crate::temas::MAXIMO_DA_IMAGEM,
                ),
                self.onde_fundo,
            ));
        }
    }

    pub(super) fn menu_de_organizacao(&mut self, ui: &mut Ui) {
        let e = self.valores();
        let h = &e.home;
        let mut inicio: Vec<(&str, String)> = Vec::new();
        let mut coluna: Vec<(&str, String)> = Vec::new();
        c::subtitulo(ui, t(T::BotoesDoInicio));
        if let Some(v) = segmento(
            ui,
            T::Posicao,
            h.posicionar.nome(),
            &[
                (Posicionar::Coluna.nome(), T::EmColuna),
                (Posicionar::Linha.nome(), T::EmLinha),
                (Posicionar::Grade.nome(), T::EmGrade),
            ],
        ) {
            inicio.push(("layout", v));
        }
        let lados = |a: T, b: T| {
            [
                (Alinhar::Comeco.nome(), a),
                (Alinhar::Meio.nome(), T::NoMeio),
                (Alinhar::Fim.nome(), b),
            ]
        };
        if let Some(v) = segmento(
            ui,
            T::NaHorizontal,
            h.alinhar.nome(),
            &lados(T::Esquerda, T::Direita),
        ) {
            inicio.push(("align", v));
        }
        if let Some(v) = segmento(
            ui,
            T::NaVertical,
            h.ajustar.nome(),
            &lados(T::EmCima, T::Embaixo),
        ) {
            inicio.push(("justify", v));
        }
        if let Some(v) = faixa(ui, T::EspacoEntreBotoes, h.espaco, 0.0..=48.0, 1.0, "px") {
            inicio.push(("gap", v));
        }
        legenda(ui, T::Ordem);
        for (i, tela) in h.ordem.iter().enumerate() {
            ui.horizontal(|ui| {
                for (icone, nome, outro) in [
                    (Icone::Cima, T::Subir, i.checked_sub(1)),
                    (Icone::Baixo, T::Descer, (i < 2).then_some(i + 1)),
                ] {
                    if Botao::icone(icone, t(nome))
                        .cara(Cara::Leve)
                        .minimo(vec2(30.0, 30.0))
                        .ativo(outro.is_some())
                        .mostrar(ui)
                        .clicked()
                        && let Some(outro) = outro
                    {
                        let mut ordem = h.ordem;
                        ordem.swap(i, outro);
                        inicio.push(("order", ordem.map(Tela::nome).join(" ")));
                    }
                }
                c::texto(ui, t(nome_da_tela(*tela)));
            });
        }
        ui.add_space(6.0);
        c::subtitulo(ui, t(T::ParteColuna));
        if let Some(v) = segmento(
            ui,
            T::Posicao,
            e.lado_da_coluna.nome(),
            &[
                ("left", T::Esquerda),
                ("right", T::Direita),
                ("top", T::EmCima),
                ("bottom", T::Embaixo),
            ],
        ) {
            coluna.push(("position", v));
        }
        if let Some(v) = faixa(
            ui,
            T::Largura,
            e.largura_da_coluna,
            120.0..=260.0,
            2.0,
            "px",
        ) {
            coluna.push(("width", v));
        }
        self.mudar_parte(Parte::Home, inicio);
        self.mudar_parte(Parte::Sidebar, coluna);
        egui::Frame::new().show(ui, |ui| c::apoio(ui, t(T::OrganizacaoExplica)));
    }
}
